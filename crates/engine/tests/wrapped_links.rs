use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use sdl_engine::parse_url;

#[test]
fn decodes_all_three_wrappers() {
    let url = "https://example.test/file.zip?key=a%2Bb&mirror=2";
    let cases = [
        format!("  ThUnDeR://{}  ", STANDARD.encode(format!("AA{url}ZZ"))),
        format!(
            "flashget://{}/&client=1",
            STANDARD_NO_PAD.encode(format!("[FLASHGET]{url}[FLASHGET]"))
        ),
        format!(
            "flashget://{}",
            STANDARD.encode(format!("[FLASHGET]{url}[/FLASHGET]"))
        ),
        format!("qqdl://{}", STANDARD_NO_PAD.encode(url)),
    ];
    for wrapped in cases {
        assert_eq!(parse_url(&wrapped).unwrap().as_str(), url);
    }
}

#[test]
fn preserves_a_trailing_base64_slash_and_decodes_gbk() {
    let url = "https://example.test/ab?x=?";
    let payload = STANDARD.encode(url);
    assert!(payload.ends_with('/'));
    assert_eq!(
        parse_url(&format!("qqdl://{payload}")).unwrap().as_str(),
        url
    );

    let gbk = STANDARD.encode(b"ftp://example.test/\xce\xc4\xbc\xfe.zip");
    assert_eq!(
        parse_url(&format!("qqdl://{gbk}")).unwrap().as_str(),
        "ftp://example.test/%E6%96%87%E4%BB%B6.zip"
    );
}

#[test]
fn passes_inner_magnet_and_ed2k_links_through_the_normal_parser() {
    for url in [
        "magnet:?xt=urn:btih:0123456789012345678901234567890123456789",
        "ed2k://|file|file.bin|1|0123456789ABCDEF0123456789ABCDEF|/|sources,127.0.0.1:4662|/",
    ] {
        let wrapped = format!("qqdl://{}", STANDARD.encode(url));
        assert_eq!(parse_url(&wrapped).unwrap(), parse_url(url).unwrap());
    }
}

#[test]
fn rejects_malformed_nested_and_unsupported_links() {
    for wrapped in [
        "qqdl://".into(),
        "qqdl://???".into(),
        format!("thunder://{}", STANDARD.encode("https://example.test/")),
        format!("qqdl://{}", STANDARD.encode("relative.zip")),
        format!("qqdl://{}", STANDARD.encode("file:///local.zip")),
        format!("qqdl://{}", STANDARD.encode("qqdl://YQ==")),
    ] {
        assert!(parse_url(&wrapped).is_err(), "accepted {wrapped}");
    }
}
