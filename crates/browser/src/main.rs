//! Configure a Webcore-owned browser. The library owns the native GUI and pages.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut initial_url = None;
    let mut new_tab_url = None;
    let mut cache_dir = Some(String::from("snapshot_cache"));
    let mut debug_port: Option<u16> = None;
    let mut headless = false;
    let mut width: f32 = 1280.0;
    let mut height: f32 = 900.0;
    let mut no_images = false;
    let mut chrome_port: u16 = 0;
    let mut chrome_srgb = false;
    let mut profile_enabled = false;
    let mut media_profile_enabled = false;
    let mut chrome = webcore::browser::BrowserChrome::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--cached" => {
                cache_dir = Some(String::from("snapshot_cache"));
            }
            "--cache" => {
                i += 1;
                if i < args.len() {
                    match args[i].trim().to_ascii_lowercase().as_str() {
                        "on" | "true" | "1" | "yes" => {
                            cache_dir = Some(String::from("snapshot_cache"));
                        }
                        "off" | "false" | "0" | "no" => {
                            cache_dir = None;
                        }
                        other => {
                            eprintln!(
                                "[browser] ignoring unknown --cache value '{other}' (use on/off)"
                            );
                        }
                    }
                }
            }
            "--no-cache" => {
                cache_dir = None;
            }
            "--cache-dir" => {
                i += 1;
                if i < args.len() {
                    cache_dir = Some(args[i].clone());
                }
            }
            "--debug-port" | "--port" => {
                i += 1;
                if i < args.len() {
                    debug_port = args[i].parse().ok();
                }
            }
            "--no-chrome" | "--app" => {
                chrome = webcore::browser::BrowserChrome::NONE;
            }
            "--no-address-bar" => {
                chrome.address_bar = false;
            }
            "--no-tabs" => {
                chrome.tabs = false;
            }
            "--new-tab-url" => {
                i += 1;
                new_tab_url = args.get(i).cloned();
            }
            "--no-navigation-buttons" => {
                chrome.navigation_buttons = false;
            }
            "--headless" => {
                headless = true;
                if debug_port.is_none() {
                    debug_port = Some(9222);
                }
            }
            "--width" => {
                i += 1;
                if i < args.len() {
                    width = args[i].parse().unwrap_or(1280.0);
                }
            }
            "--height" => {
                i += 1;
                if i < args.len() {
                    height = args[i].parse().unwrap_or(900.0);
                }
            }
            "--no-images" => {
                no_images = true;
            }
            "--profile" => {
                profile_enabled = true;
            }
            "--media-profile" => {
                media_profile_enabled = true;
                profile_enabled = true;
            }
            "--chrome" => {
                chrome_port = 9223;
            }
            "--chrome-srgb" => {
                chrome_srgb = true;
            }
            "--chrome-port" => {
                i += 1;
                if i < args.len() {
                    chrome_port = args[i].parse().unwrap_or(9223);
                }
            }
            other => {
                if initial_url.is_none() && !other.starts_with("--") {
                    initial_url = Some(other.to_string());
                }
            }
        }
        i += 1;
    }

    if profile_enabled {
        webcore::profile::enable();
    }
    if media_profile_enabled {
        webcore::profile::enable_media();
    }
    let options = webcore::browser::BrowserOptions {
        width,
        height,
        chrome,
        url_overrides: webcore::browser::BrowserUrlOverrides {
            newtab: new_tab_url,
        },
        loading: webcore::PageLoadOptions {
            cache_dir,
            load_images: !no_images,
            ..Default::default()
        },
        debug: webcore::browser::BrowserDebugOptions {
            port: debug_port,
            chrome_port,
            chrome_srgb,
        },
        ..Default::default()
    };
    if headless {
        webcore::browser::run_debug_server(initial_url, options);
    } else {
        let mut browser = webcore::browser::Browser::open(options).expect("create browser context");
        if let Some(url) = initial_url {
            browser.navigate(url);
        }
        browser.run().expect("run browser");
    }
}
