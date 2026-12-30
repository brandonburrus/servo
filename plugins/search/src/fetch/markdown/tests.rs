use super::*;

fn read(html: &str) -> Readable {
    let base = Url::parse("https://a.com/docs/page").expect("an address");
    from_html(html, &base).expect("a page")
}

fn text(html: &str) -> String {
    read(html).text
}

#[test]
fn a_page_is_its_text_without_what_is_around_it() {
    let page = "<!doctype html><html><head><title> A\n page </title><style>x{}</style></head>\
        <body><header><a href=/>Home</a></header><nav>Menu</nav><h1>Hello</h1>\
        <p>Some <b>bold</b> text and <code>code</code>.</p><ul><li>one</li><li>two</li></ul>\
        <!-- a note --><script>evil()</script><noscript>Turn it on</noscript>\
        <aside>Ads</aside><footer>Legal</footer></body></html>";
    let page = read(page);
    assert_eq!(page.title.as_deref(), Some("A page"));
    assert_eq!(
        page.text,
        "# Hello\n\nSome **bold** text and `code`.\n\n- one\n- two"
    );
}

#[test]
fn the_main_part_is_preferred_when_it_has_enough_in_it() {
    let long = "word ".repeat(60);
    let page = format!("<body><div>Around</div><main><h1>T</h1><p>{long}</p></main></body>");
    assert!(!text(&page).contains("Around"));
    let page = format!("<body><div>Around</div><article><p>{long}</p></article></body>");
    assert!(!text(&page).contains("Around"));
    // One in a list of articles is not the page.
    let page = format!("<body><p>{long}</p><article>A</article><article>B</article></body>");
    assert!(text(&page).contains('B') && text(&page).contains("word"));
    let page = "<body><p>Everything is here</p><main></main></body>";
    assert_eq!(text(page), "Everything is here");
}

#[test]
fn a_menu_beside_the_only_article_goes() {
    let long = "word ".repeat(60);
    let page =
        format!("<main><aside>Menu</aside><article><h1>T</h1><p>{long}</p></article></main>");
    assert!(!text(&page).contains("Menu"));
    let page = format!("<main><h1>T</h1><article><p>{long}</p></article></main>");
    assert!(text(&page).contains("# T"));
}

#[test]
fn a_list_of_single_lines_is_close_together() {
    let list = "<ul><li><p>a</p></li><li><div>b</div><ul><li><p>c</p></li></ul></li></ul>";
    assert_eq!(text(list), "- a\n- b\n\n  - c");
    assert_eq!(tidy("- a\n\n  more\n\n- b"), "- a\n\n  more\n\n- b");
}

#[test]
fn a_note_in_the_main_part_stays_and_its_menu_goes() {
    let long = "word ".repeat(60);
    let page = format!(
        "<main><header><h1>T</h1></header><nav>On this page</nav><p>{long}</p>\
         <aside>Take care</aside><footer>Edit</footer></main>"
    );
    let text = text(&page);
    assert!(text.contains("# T") && text.contains("Take care"), "{text}");
    assert!(!text.contains("On this page") && !text.contains("Edit"));
}

#[test]
fn hidden_elements_are_left_out_whatever_they_are() {
    for hidden in [
        "<p hidden>SECRET</p>",
        "<p aria-hidden=true>SECRET</p>",
        "<my-box hidden>SECRET</my-box>",
        "<span style='color:red; Display : NONE !important'>SECRET</span>",
        "<div style='visibility:hidden'><b>SECRET</b></div>",
        "<div style='font-size:0px'>SECRET</div>",
        "<div style='opacity:0'>SECRET</div>",
        "<div role=dialog>SECRET</div>",
        "<template>SECRET</template>",
        "<!-- SECRET -->",
        "<pre><code>x<span hidden>SECRET</span></code></pre>",
        "<h2 hidden>SECRET</h2>",
        "<a hidden href=/x>SECRET</a>",
        "<img hidden alt=SECRET src=/x>",
    ] {
        let text = text(&format!("<body><p>Seen</p>{hidden}</body>"));
        assert!(
            text.contains("Seen") && !text.contains("SECRET"),
            "{hidden}: {text}"
        );
    }
}

#[test]
fn what_a_reader_can_open_is_kept() {
    let page = "<body><div role=tabpanel hidden>npm i x</div><p hidden=until-found>Found</p>\
        <details><summary>More</summary>Inside</details><p style='opacity:0.9'>Pale</p></body>";
    let text = text(page);
    for part in ["npm i x", "Found", "More", "Inside", "Pale"] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

#[test]
fn characters_that_cannot_be_seen_are_removed() {
    let page = "<p>a\u{200b}b\u{202e}c\u{e0041}d&#27;[31me</p>";
    // What started a terminal sequence is gone, so the rest is harmless text.
    assert_eq!(text(page), "abcd[31me");
}

#[test]
fn links_are_whole_addresses() {
    assert_eq!(
        text("<p>See <a href='../b?c#d'>that <i>page</i></a> now</p>"),
        "See [that *page*](https://a.com/b?c#d) now"
    );
    assert_eq!(text("<p><a href='#part'>here</a></p>"), "here");
    assert_eq!(text("<p><a href='/docs/page#part'>here</a></p>"), "here");
    assert_eq!(text("<p><a href='javascript:x()'>run</a></p>"), "run");
    assert_eq!(text("<p>x<a href='/y'></a></p>"), "x");
    assert_eq!(
        text("<p><a href='/a_(b)'>x</a></p>"),
        "[x](<https://a.com/a_(b)>)"
    );
    let page = "<head><base href='https://b.com/z/'></head><body><a href=q>x</a></body>";
    assert_eq!(text(page), "[x](https://b.com/z/q)");
}

#[test]
fn a_card_that_is_a_link_keeps_its_blocks() {
    let text = text("<a href=/x><h3>Start</h3><p>Begin here</p></a>");
    assert_eq!(text, "### Start\n\nBegin here\n\n<https://a.com/x>");
}

#[test]
fn a_heading_is_one_plain_line() {
    for (html, line) in [
        ("<h2 id=a>Text <a href='#a'>#</a></h2>", "## Text"),
        ("<h2><a href='#a'>Text</a></h2>", "## Text"),
        ("<h3><a href='/x'>Text</a></h3>", "### Text"),
        ("<h2><button>Files</button></h2>", "## Files"),
        ("<h1>Two<br>lines</h1>", "# Two lines"),
        ("<h2><a aria-hidden=true href='#a'>¶</a>T</h2>", "## T"),
    ] {
        assert_eq!(text(html), line, "{html}");
    }
    assert_eq!(text("<p>x</p><h2></h2>"), "x");
}

#[test]
fn code_keeps_its_lines_and_its_language() {
    let plain = "<pre><code class='hljs language-rust'>fn a() {\n    b();\n}\n</code></pre>";
    assert_eq!(text(plain), "```rust\nfn a() {\n    b();\n}\n```");
    let lines = "<pre data-language=jsonc><code><div class=ec-line><div class=code>{</div></div>\
        <div class=ec-line><div class=code>  <span>\"a\"</span>: 1</div></div>\
        <div class=ec-line></div><div class=ec-line><div class=code>}</div></div></code></pre>";
    assert_eq!(text(lines), "```jsonc\n{\n  \"a\": 1\n\n}\n```");
    let github = "<div class='highlight highlight-source-yaml'><pre>a: 1\nb: 2</pre></div>";
    assert_eq!(text(github), "```yaml\na: 1\nb: 2\n```");
    let breaks = "<pre>one<br>two<button>Copy</button></pre>";
    assert_eq!(text(breaks), "```\none\ntwo\n```");
    let beside = "<pre><code class=language-js>a</code><div><span>javascript</span></div></pre>";
    assert_eq!(text(beside), "```js\na\n```");
    let named = "<pre><code><button>go</button>(1)<button>Copy code</button></code></pre>";
    assert_eq!(text(named), "```\ngo(1)\n```");
    assert_eq!(text("<pre>a ``` b</pre>"), "````\na ``` b\n````");
    assert_eq!(text("<p>x</p><pre> </pre>"), "x");
    assert_eq!(text("<pre class='language-<b>'>a</pre>"), "```\na\n```");
}

#[test]
fn empty_lines_in_code_stay() {
    assert_eq!(text("<pre>a\n\n\n\nb</pre>"), "```\na\n\n\n\nb\n```");
    assert_eq!(tidy("a\n\n\n\nb  \n\n"), "a\n\nb");
}

#[test]
fn a_table_is_not_padded() {
    let table = "<table><thead><tr><th>Name</th><th>What it does</th></tr></thead>\
        <tbody><tr><td>a</td><td>b</td></tr></tbody></table>";
    assert_eq!(text(table), "| Name | What it does |\n| - | - |\n| a | b |");
}

#[test]
fn a_picture_is_what_it_shows() {
    assert_eq!(
        text("<img src=/p.png alt='A chart'>"),
        "![A chart](https://a.com/p.png)"
    );
    assert_eq!(text("<p>x<img src=/p.png></p>"), "x");
    assert_eq!(
        text("<img src='data:image/png;base64,AAAA' alt=Dot>"),
        "Dot"
    );
}

#[test]
fn a_page_built_as_a_trap_is_not_followed() {
    let deep = format!("<body><p>Top</p>{}x", "<div>".repeat(2_000));
    assert_eq!(text(&deep), "Top");
    let pre = format!("<body><p>Top</p><pre>{}x</pre>", "<span>".repeat(2_000));
    assert_eq!(text(&pre), "Top");
    assert_eq!(text(""), "");
}

#[test]
fn a_page_that_would_keep_the_parser_busy_is_refused() {
    let base = Url::parse("https://a.com/").expect("an address");
    let again: String = (0..2_000).map(|n| format!("<b id={n}>")).collect();
    // The parser ignores the end tags in these tables, so the `b`s stay open.
    let in_tables: String = (0..1_000)
        .map(|n| format!("<b a={n}><table><td></b></table>"))
        .collect();
    for page in [
        format!("<p>{again}{}", "</p><p>x".repeat(1_000)),
        format!("<div>{in_tables}</div>{}", "<p>x</p>".repeat(10_000)),
        format!("{}{}", "<blockquote>".repeat(200), "x<br>".repeat(20_000)),
        format!("{}<pre>{}", "<ul><li>".repeat(60), "x\n".repeat(50_000)),
    ] {
        assert_eq!(from_html(&page, &base), None, "{}", &page[..40]);
    }
    for page in [
        "<div>a</div>".repeat(30_000),
        "<p><b>a</b>".repeat(30_000),
        "<ul><li>a<ul><li>b</ul></ul>".repeat(10_000),
        format!("<script>{}</script>", "'<div>'".repeat(30_000)),
        format!("<!-- {} -->", "<div>".repeat(30_000)),
        format!("<template><p>é</p></template>{}", "é".repeat(3_000)),
        "<img src=a><br>".repeat(30_000),
    ] {
        assert!(from_html(&page, &base).is_some(), "{}", &page[..40]);
    }
}

#[test]
fn text_that_a_reader_does_not_see_is_left_out_however_it_is_hidden() {
    for hidden in [
        "aria-hidden=TRUE",
        "style='display:none ! important'",
        "style='display: none/**/'",
        "style='visibility:hidden'",
    ] {
        assert_eq!(text(&format!("<p>a</p><p {hidden}>b</p>")), "a", "{hidden}");
    }
    assert_eq!(
        tidy("a\u{3164}\u{34f}\u{e0101}b 👩\u{200d}💻"),
        "ab 👩\u{200d}💻"
    );
}
