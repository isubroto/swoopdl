use sdl_grabber::robots::Robots;

#[test]
fn github_folder_exclusion_is_real_and_explained_without_secrets() {
    // Relevant wildcard rule from https://github.com/robots.txt, 2026-11-29.
    let robots = Robots::parse("User-agent: *\nDisallow: /*/tree/\n");
    for folder in ["app", ".github"] {
        let path = format!("/FortoGraphy/prism-download-manager/tree/main/{folder}");
        assert!(!robots.allows(&path));
        let url = format!("https://user:secret@github.com{path}?token=hidden#private")
            .parse()
            .unwrap();
        let reason = sdl_grabber::robots::denial_reason(&url);
        assert!(reason.contains("https://github.com/robots.txt"));
        assert!(reason.contains("whole default branch"));
        for secret in ["secret", "hidden", "private", "user:"] {
            assert!(!reason.contains(secret));
        }
    }
    assert!(robots.allows("/FortoGraphy/prism-download-manager"));
    assert!(robots.allows("/FortoGraphy/prism-download-manager/archive/refs/heads/main.zip"));
}

#[test]
fn robots_longest_match_allow_tie_and_agent_groups() {
    let r = Robots::parse(
        "User-agent: *\nDisallow: /all\n\nUser-agent: SwoopdlGrabber\nDisallow: /private\nAllow: /private/open\nDisallow: /private/open\nDisallow: /*.pdf$\n",
    );
    assert!(!r.allows("/private/secret"));
    assert!(r.allows("/private/open"));
    assert!(r.allows("/all"));
    assert!(!r.allows("/file.pdf"));
    assert!(r.allows("/file.pdf?view=1"));
}

#[test]
fn malformed_percent_before_unicode_does_not_panic() {
    let r = Robots::parse("User-agent: *\nDisallow: /%€\n");
    assert!(!r.allows("/%€"));
}
