pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_page(title: &str, lede: &str, notice: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <meta name="color-scheme" content="dark">
    <title>{title}</title>
    <style>
      :root {{
        --vault: #141026;
        --dusk-raised: #2a1f3b;
        --miasma: #9daf95;
        --gilt: #e2b45c;
        --gilt-bright: #f0cb7e;
        --bone: #ece6da;
        --ash: #a49db0;
        --hairline: rgb(236 230 218 / 0.14);
        --font-display: "IM Fell English", "Iowan Old Style", Georgia, serif;
        --font-sans: "Alegreya Sans", system-ui, sans-serif;
        color-scheme: dark;
      }}
      * {{ box-sizing: border-box; margin: 0; padding: 0; }}
      html, body {{ min-height: 100%; }}
      body {{
        background: var(--vault);
        color: var(--bone);
        font-family: var(--font-sans);
        -webkit-font-smoothing: antialiased;
        display: flex;
        align-items: center;
        justify-content: center;
        min-height: 100vh;
        padding: 2.5rem 1rem;
      }}
      ::selection {{ background: rgb(226 180 92 / 0.3); color: var(--bone); }}
      main {{
        width: 100%;
        max-width: 28rem;
        border: 1px solid var(--hairline);
        background: var(--dusk-raised);
        padding: 2rem;
      }}
      header {{ text-align: center; }}
      h1 {{
        font-family: var(--font-display);
        font-weight: 400;
        font-size: 1.875rem;
        line-height: 1.25;
        color: var(--bone);
      }}
      h1 em {{ color: var(--gilt-bright); }}
      .lede {{ margin-top: 0.75rem; font-size: 0.875rem; line-height: 1.5; color: var(--ash); }}
      .notice {{
        margin-top: 1.5rem;
        border-left: 2px solid var(--hairline);
        background: rgb(20 16 38 / 0.6);
        padding: 0.75rem 1rem;
        font-size: 0.875rem;
        line-height: 1.5;
      }}
      .notice.lit {{ border-left-color: rgb(226 180 92 / 0.6); }}
      .notice.mist {{ border-left-color: var(--miasma); }}
      .notice-title {{ font-weight: 500; }}
      .notice.lit .notice-title {{ color: var(--gilt); }}
      .notice.mist .notice-title {{ color: var(--miasma); }}
      .notice-body {{ margin-top: 0.25rem; color: rgb(236 230 218 / 0.9); }}
    </style>
  </head>
  <body>
    <main>
      <header>
        <h1>Lampas Launcher <em>sign-in</em></h1>
        <p class="lede">{lede}</p>
      </header>
      {notice}
    </main>
  </body>
</html>"#
    )
}

pub fn render_success_html() -> String {
    render_page(
        "Signed in · Lampas Launcher",
        "The launcher is connected to your Lampas account.",
        r#"<div class="notice lit" role="status">
        <p class="notice-title">Signed in</p>
        <div class="notice-body">Close this tab and return to the Lampas Launcher.</div>
      </div>"#,
    )
}

pub fn render_error_html(message: &str) -> String {
    let escaped = escape_html(message);
    let notice = format!(
        r#"<div class="notice mist" role="alert">
        <p class="notice-title">Sign-in failed</p>
        <div class="notice-body">{escaped}</div>
      </div>"#
    );
    render_page(
        "Sign-in failed · Lampas Launcher",
        "The launcher couldn't connect to your Lampas account.",
        &notice,
    )
}
