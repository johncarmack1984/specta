//! Runs the generated VCL in Vinyl Cache and checks each URL it hands on.
//!
//! Set `SPECTA_VINYL_TREE` to a built `vinyl-cache` source tree. The tests
//! write the generated VCL and `.vtc` files that send URLs through it, then
//! run the tree's `vinyltest` twice, the second time with the PCRE2 JIT off.
//! They send a seeded corpus with sorting off and then on, send it again
//! through the same VCL on an edge and a shield in front of a server that
//! reports the URL it receives, and send URLs at the size limits. Without
//! the variable the tests report that they skipped.

#[path = "support/cases.rs"]
mod cases;
#[path = "support/vinyl.rs"]
mod vinyl;

use std::{
    cmp::Ordering,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use proptest::{
    strategy::{Strategy, ValueTree},
    test_runner::{Config, RngAlgorithm, TestRng, TestRunner},
};

use cases::{CASES, HOST};
use specta_cache_key::{Dialect, Profile, Route, Routes, Vcl};
use vinyl::{run_vinyltest, tree, vtc_string};

const SEED: [u8; 32] = *b"specta-vcl in vinyld, same seed!";
const SAMPLES: usize = 1500;

/// The URLs to send, as `(case index, url)`.
fn corpus() -> Vec<(usize, String)> {
    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::from_seed(RngAlgorithm::ChaCha, &SEED),
    );
    let strategy = cases::urls();
    let mut urls = Vec::with_capacity(SAMPLES + 8);
    while urls.len() < SAMPLES {
        let (index, url) = strategy
            .new_tree(&mut runner)
            .expect("the strategy yields URLs")
            .current();
        // A request line cannot hold a space or a control character.
        if url.bytes().all(|byte| byte > b' ' && byte != 0x7f) {
            urls.push((index, url));
        }
    }

    // URLs around the 4096-byte bound.
    if let Some(case) = CASES.first() {
        for len in [4095_usize, 4096, 4097] {
            let mut url = format!("{}?cursor=x&utm_source=", case.path);
            url.push_str(&"j".repeat(len.saturating_sub(url.len())));
            urls.push((0, url));
        }
    }
    urls
}

/// What the edge in the VCL above checks for in `vcl_recv`: a `token` key
/// anywhere after a `?` or `&`, as a token check would.
const EDGE_READ: &str = r"[?&]token(=|&|$)";

/// Whether [`EDGE_READ`] matches `url`.
fn edge_reads_token(url: &str) -> bool {
    url.match_indices(['?', '&']).any(|(index, _)| {
        url.get(index + 1..)
            .and_then(|rest| rest.strip_prefix("token"))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['=', '&']))
    })
}

/// Whether `std.querysort` may order two different parameters of `url`
/// either way, which `qsort` leaves to the platform.
fn has_ties(url: &str) -> bool {
    let Some((_, query)) = url.split_once('?') else {
        return false;
    };
    let params: Vec<&str> = query.split('&').filter(|param| !param.is_empty()).collect();
    params.iter().enumerate().any(|(index, a)| {
        params
            .iter()
            .skip(index + 1)
            .any(|b| a != b && cases::compare_params(a, b) == Ordering::Equal)
    })
}

fn vtc(vcl_path: &Path, corpus: &[(usize, String)], sort: bool) -> Result<String, String> {
    // With sorting on, the generated file imports std, and importing it here
    // as well must be accepted.
    let import = if sort { "\timport std;\n" } else { "" };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "vtest \"specta-cache-key differential, sort {sort}\"\n\n\
         vinyl v1 -vcl {{\n\
         {import}\
         \tbackend default none;\n\
         \tinclude \"{}\";\n\
         \tsub vcl_recv {{\n\
         \t\tif (req.url ~ \"{EDGE_READ}\") {{\n\
         \t\t\tset req.http.x-edge = \"token\";\n\
         \t\t}}\n\
         \t\treturn (synth(200));\n\
         \t}}\n\
         \tsub vcl_hash {{\n\
         \t\tcall specta_filter;\n\
         \t}}\n\
         \tsub vcl_synth {{\n\
         \t\tset resp.http.x-url = req.url;\n\
         \t\tif (req.http.x-edge) {{\n\
         \t\t\tset resp.http.x-edge = req.http.x-edge;\n\
         \t\t}}\n\
         \t\tset resp.body = req.url;\n\
         \t\treturn (deliver);\n\
         \t}}\n\
         }} -start\n\n\
         client c1 {{",
        vcl_path.display()
    );

    for (position, (index, url)) in corpus.iter().enumerate() {
        let case = CASES
            .get(*index)
            .ok_or_else(|| format!("no case {index}"))?;
        let expected = cases::expected(case, url, 4096, sort, Dialect::Vinyl);
        if sort && has_ties(&expected) {
            continue;
        }
        cases::same_origin(case, &cases::edge_consumed(url, 4096), &expected, sort)
            .map_err(|error| format!("corpus URL {url} breaks the invariant: {error}"))?;
        // `vcl_recv` sees the token, which `vcl_hash` then drops.
        let edge = if edge_reads_token(url) {
            "\"token\""
        } else {
            "<undef>"
        };
        let (url, expected) = (vtc_string(url), vtc_string(&expected));
        let _ = writeln!(
            out,
            "\ttxreq -url \"{url}\" -hdr \"Host: {HOST}\"\n\trxresp\n\texpect resp.body == \"{expected}\"\n\texpect resp.http.x-edge == {edge}"
        );
        // HEAD shares GET's filtering, and every other method is left alone.
        if position % 10 == 0 && expected.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
            let _ = writeln!(
                out,
                "\ttxreq -req HEAD -url \"{url}\" -hdr \"Host: {HOST}\"\n\trxresp -no_obj\n\texpect resp.http.x-url == \"{expected}\"\n\
                 \ttxreq -req POST -url \"{url}\" -hdr \"Host: {HOST}\"\n\trxresp\n\texpect resp.body == \"{url}\""
            );
        }
    }

    // Headers that nearly fill the request size limit leave the URL copies,
    // and querysort's pointer per parameter, room in the workspace. Each
    // header stays under `http_req_hdr_len`.
    if let Some(case) = CASES.first() {
        let filler = "b".repeat(6_500);
        let headers: String = (1..=4)
            .map(|n| format!(" -hdr \"x-big-{n}: {filler}\""))
            .collect();
        let mut long = format!("{}?cursor=x&utm_source=", case.path);
        long.push_str(&"j".repeat(4096_usize.saturating_sub(long.len())));
        let many = format!("{}?{}", case.path, "limit=1&".repeat(500));
        for url in [long, many] {
            let expected = cases::expected(case, &url, 4096, sort, Dialect::Vinyl);
            let _ = writeln!(
                out,
                "\ttxreq -url \"{url}\" -hdr \"Host: {HOST}\"{headers}\n\trxresp\n\texpect resp.status == 200\n\texpect resp.body == \"{expected}\""
            );
        }
    }

    // A signature check scans the whole query, one PCRE2 call over a URL near
    // the length bound, so it must stay inside Vinyl's match limits.
    if let Some(case) = CASES.iter().find(|case| !case.passthrough.is_empty()) {
        let scan = format!("{}?{}", case.path, "a=1&".repeat(1000));
        let signed = format!("{scan}X-Amz-Signature=abc");
        for url in [scan, signed] {
            let expected = cases::expected(case, &url, 4096, sort, Dialect::Vinyl);
            let _ = writeln!(
                out,
                "\ttxreq -url \"{url}\" -hdr \"Host: {HOST}\"\n\trxresp\n\texpect resp.status == 200\n\texpect resp.body == \"{expected}\""
            );
        }
    }
    out.push_str("} -run\n");
    Ok(out)
}

/// A shield (`v2`) running the same VCL as the edge (`v1`): the URL the
/// origin receives, which the shield reports, must be the one a single tier
/// would hand on.
fn shield_vtc(vcl_path: &Path, corpus: &[(usize, String)]) -> Result<String, String> {
    let include = vcl_path.display();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "vtest \"specta-cache-key behind a shield\"\n\n\
         server s0 {{\n\
         \trxreq\n\
         \ttxresp -hdr \"Connection: close\"\n\
         }} -dispatch\n\n\
         vinyl v2 -vcl {{\n\
         \tbackend default {{ .host = \"${{s0_addr}}\"; .port = \"${{s0_port}}\"; }}\n\
         \tinclude \"{include}\";\n\
         \tsub vcl_recv {{\n\
         \t\treturn (pass);\n\
         \t}}\n\
         \tsub vcl_hash {{\n\
         \t\tcall specta_filter;\n\
         \t}}\n\
         \tsub vcl_backend_response {{\n\
         \t\tset beresp.http.x-origin-url = bereq.url;\n\
         \t}}\n\
         }} -start\n\n\
         vinyl v1 -vcl {{\n\
         \tbackend default {{ .host = \"${{v2_addr}}\"; .port = \"${{v2_port}}\"; }}\n\
         \tinclude \"{include}\";\n\
         \tsub vcl_recv {{\n\
         \t\treturn (pass);\n\
         \t}}\n\
         \tsub vcl_hash {{\n\
         \t\tcall specta_filter;\n\
         \t}}\n\
         }} -start\n\n\
         client c1 -connect ${{v1_sock}} {{"
    );
    let printable = |text: &str| text.bytes().all(|byte| (0x21..=0x7e).contains(&byte));
    for (index, url) in corpus.iter().take(400) {
        let case = CASES
            .get(*index)
            .ok_or_else(|| format!("no case {index}"))?;
        let expected = cases::expected(case, url, 4096, false, Dialect::Vinyl);
        if !printable(url) || !printable(&expected) {
            continue;
        }
        let (url, expected) = (vtc_string(url), vtc_string(&expected));
        let _ = writeln!(
            out,
            "\ttxreq -url \"{url}\" -hdr \"Host: {HOST}\"\n\trxresp\n\texpect resp.http.x-origin-url == \"{expected}\""
        );
    }
    out.push_str("} -run\n");
    Ok(out)
}

/// URLs at the size limits: Vinyl fails a request whose regex runs past
/// `pcre2_match_limit` or `pcre2_depth_limit`, so the whole-URL scans (the
/// guard and the signature check) must stay inside them however many
/// segments the query has, with `max_url_len` raised as far as Vinyl's own
/// request limits go.
fn limits_vtc(vcl_path: &Path, max_len: usize) -> String {
    let s3 = "/media/clip.mp4";
    let page = "/page";
    let fill = |prefix: String, segment: &str, tail: &str| {
        let mut url = prefix;
        while url.len() + segment.len() + tail.len() <= max_len {
            url.push_str(segment);
        }
        url.push_str(tail);
        url
    };
    let urls = [
        // Every segment empty, the signature last.
        fill(format!("{s3}?"), "&", "X-Amz-Signature=abc"),
        fill(format!("{s3}?"), "a=1&", "X-Amz-Signature=abc"),
        // No signature: the filter runs over every segment.
        fill(format!("{s3}?"), "&", "versionId=1"),
        fill(format!("{page}?"), "utm_source=x&", "cursor=1"),
        // One byte past the bound: the guard refuses it.
        fill(format!("{page}?"), "&", "cursor=1") + "2",
    ];
    let mut out = format!(
        "vtest \"specta-cache-key at the size limits\"\n\n\
         vinyl v1 -arg \"-p http_req_size=131072 -p workspace_client=1m\" -vcl {{\n\
         \tbackend default none;\n\
         \tinclude \"{}\";\n\
         \tsub vcl_recv {{\n\
         \t\treturn (synth(200));\n\
         \t}}\n\
         \tsub vcl_hash {{\n\
         \t\tcall specta_filter;\n\
         \t}}\n\
         \tsub vcl_synth {{\n\
         \t\tset resp.body = req.url;\n\
         \t\treturn (deliver);\n\
         \t}}\n\
         }} -start\n\n\
         client c1 {{\n",
        vcl_path.display()
    );
    for url in urls {
        let case = CASES
            .iter()
            .find(|case| url.starts_with(&format!("{}?", case.path)));
        let expected = case.map_or_else(
            || url.clone(),
            |case| cases::expected(case, &url, max_len, false, Dialect::Vinyl),
        );
        let _ = writeln!(
            out,
            "\ttxreq -url \"{url}\" -hdr \"Host: {HOST}\"\n\trxresp\n\texpect resp.status == 200\n\texpect resp.body == \"{expected}\""
        );
    }
    out.push_str("} -run\n");
    out
}

fn scratch() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("specta-cache-key-vinyltest");
    fs::create_dir_all(&dir).expect("the scratch directory exists");
    dir
}

#[test]
fn vinyld_hands_on_the_urls_the_spec_expects() {
    let Some(tree) = tree() else {
        return;
    };
    let dir = scratch();
    let corpus = corpus();
    for sort in [false, true] {
        let vcl_path = dir.join(format!("specta-sort-{sort}.vcl"));
        fs::write(&vcl_path, cases::vcl(sort, Dialect::Vinyl)).expect("the VCL is written");
        let vtc = vtc(&vcl_path, &corpus, sort).expect("the corpus keeps the invariant");
        let vtc_path = dir.join(format!("differential-sort-{sort}.vtc"));
        fs::write(&vtc_path, &vtc).expect("the VTC is written");
        run_vinyltest(&tree, &vtc_path);
    }
}

#[test]
fn long_queries_stay_inside_vinyls_regex_limits() {
    let Some(tree) = tree() else {
        return;
    };
    let dir = scratch();
    for max_len in [4096, 60_000] {
        let vcl_path = dir.join(format!("specta-limits-{max_len}.vcl"));
        let routes = Routes::new()
            .route(Route::get("/page").query::<cases::Page>())
            .route(Route::get("/media/{key}").profile(Profile::s3()));
        let vcl = Vcl::default()
            .max_url_len(max_len)
            .edge_keys(cases::EDGE_KEYS.iter().copied())
            .export(&routes)
            .expect("the route table is valid");
        fs::write(&vcl_path, vcl).expect("the VCL is written");
        let vtc_path = dir.join(format!("limits-{max_len}.vtc"));
        fs::write(&vtc_path, limits_vtc(&vcl_path, max_len)).expect("the VTC is written");
        run_vinyltest(&tree, &vtc_path);
    }
}

#[test]
fn a_shield_in_front_of_the_origin_hands_on_the_same_url() {
    let Some(tree) = tree() else {
        return;
    };
    let dir = scratch();
    let vcl_path = dir.join("specta-shield.vcl");
    fs::write(&vcl_path, cases::vcl(false, Dialect::Vinyl)).expect("the VCL is written");
    let vtc = shield_vtc(&vcl_path, &corpus()).expect("the corpus names known cases");
    let vtc_path = dir.join("shield.vtc");
    fs::write(&vtc_path, &vtc).expect("the VTC is written");
    run_vinyltest(&tree, &vtc_path);
}
