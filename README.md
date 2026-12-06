# webcore

HTML/CSS editor and renderer in Rust using `tiny-skia`.

`webcore` is a high-performance, lightweight library for parsing, styling, and rendering HTML and CSS directly in Rust. Built on top of `tiny-skia`, it provides a cross-platform foundation for rendering rich text, layouts, and web content in your native desktop applications, without the overhead of a full browser engine like Chromium.

## Features

- **Rendering Engine:** Fast, software-based rendering via `tiny-skia`.
- **Styling & Layout:** Core CSS cascade and layout support.
- **Interactivity:** Content editing (`contenteditable`), event handling, and transitions.
- **Cross-Platform Windowing:** Integration with `winit`.
- **Accessibility:** Built-in `accesskit` support for screen readers.

## Getting Started

Add `webcore` to your `Cargo.toml`:

```toml
[dependencies]
webcore = "0.4.0"
```

## Minimal Example

Here is a basic example of how to parse HTML and render it to a PNG image using `webcore`.

```rust
use webcore::{load_html_with_base, Renderer};
use tiny_skia::Pixmap;

fn main() {
    let html = "<h1>Hello WebCore!</h1><p>Rendering HTML in Rust.</p>";
    
    // Parse the HTML document
    let mut doc = load_html_with_base(html, "http://localhost/");
    
    // Setup the renderer and layout the document
    let mut renderer = Renderer::new(800, 600, 1.0);
    renderer.layout(&mut doc);
    
    // Create a pixel buffer and render to it
    let mut pixmap = Pixmap::new(800, 600).unwrap();
    renderer.paint(&doc, &mut pixmap.as_mut());
    
    // Save the output to a PNG file
    pixmap.save_png("output.png").unwrap();
}
```

## Examples

### Standalone Browser

Webcore can own the native browser window, navigation controls, inspector, and
page scheduling. `BrowserView` remains available for embedded pages without
browser controls.

```rust,no_run
use webcore::browser::{Browser, BrowserChrome, BrowserOptions};

fn main() -> Result<(), winit::error::EventLoopError> {
    let mut browser = Browser::open(BrowserOptions {
        chrome: BrowserChrome::NONE,
        ..BrowserOptions::default()
    })?;
    browser.navigate("https://example.com");
    browser.run()
}
```

Use `BrowserChrome::default()` for tabs, an address bar, and navigation buttons.
Set `BrowserOptions.url_overrides.newtab` to replace the built-in new-tab page
with a host URL; the launcher exposes the same option as `--new-tab-url URL`.
`browser.handle()` exposes in-process navigation and inspector control to host
tasks. See [the inspector guide](examples/debugserver.md) for embedded inspection,
optional debug transport, and Chrome comparison. The inspector protocol is custom,
not CDP.

Hosts that build their DOM programmatically can adopt it without reparsing HTML:

```rust,no_run
let document = webcore::browser::BrowserDocument::new(webcore::parse_html(
    "<body><button id='action'>Run</button></body>",
));
let mut browser = webcore::browser::Browser::open(webcore::browser::BrowserOptions {
    chrome: webcore::browser::BrowserChrome::NONE,
    ..Default::default()
})?;
let context = browser.attach_document(document.clone());
// Host DOM operations use document.read()/write(); release the guard before
// invoking guest callbacks or calling browser/view methods.
browser.run()?;
# Ok::<(), winit::error::EventLoopError>(())
```

`BrowserGuest` optionally supplies guest callback execution and its next wake
deadline. It never paints, forwards native input, or runs an OS event loop.
Attached contexts use the same Window/Document registry as the DOM bridge;
`BrowserView::document()` and its mutable variants return scoped document guards.

## Workspace applications

Build both applications from the Webcore repository root.

```sh
cargo build --release -p browser -p wcdriver
cargo run --release -p browser -- https://example.com
cargo run --release -p wcdriver -- run examples/replay_tests/script-box.html
```

The executables are `target/release/browser` and `target/release/wcdriver`.
The browser uses Webcore's native UI. The driver uses Webcore's BabyJS
scripting adapter and supports headless tests and timeout workers.
[Driver usage and WPT setup](crates/wcdriver/README.md)

## Examples

The repository includes several examples demonstrating the capabilities of `webcore`. You can run them using `cargo run --example <name>`:

- `demo`: Combined local demo browser with a `Demos` menu for switching pages
- `animation_demo`: CSS animations
- `transitions_demo`: CSS transitions
- `contenteditable_demo`: Interactive text editing
- `markdown_demo`: Rendering markdown to HTML
- `print_demo`: Print layouts
- `layout_features`: Advanced CSS layout features
- `cascade_features`: CSS cascade rules
- `transform_filter_demo`: CSS transforms and filters
- `event_playground`: Interactive event handling

```bash
cargo run --example contenteditable_demo
```

Run the combined demo browser from the workspace root:

```bash
cargo run --manifest-path crates/webcore/Cargo.toml --example demo
```

Or from this `crates/webcore` directory:

```bash
cargo run --example demo
```

## Copyright

Copyright (c) 2026 OpenSitez.com and Youness El Andaloussi. All rights reserved.

## License

This project is dual-licensed to offer both open-source and commercial use:

**1. Open Source (GPLv3)**
If you are building an open-source application under a compatible license, you may use `webcore` under the terms of the [GNU General Public License v3.0](LICENSE-GPL) (or later).

**2. Commercial License**
If you want to use `webcore` in a proprietary, closed-source commercial product without the requirements of the GPLv3, you must purchase a Commercial License. Please contact us for pricing and details.

## Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dedicated to the public domain (or equivalent, such as the CC0 1.0 Universal public domain dedication). This ensures that all contributions can be freely incorporated into both the open-source (GPLv3) and commercial releases of the project without additional licensing restrictions.
