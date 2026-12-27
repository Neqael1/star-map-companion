use std::future::pending;

/// Resolve only when the player chooses Quit. A missing desktop or failed
/// status notifier must not shut down a working browser or phone session.
pub async fn run(url: String) {
    #[cfg(target_os = "linux")]
    if !["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
    {
        return pending().await;
    }

    #[cfg(any(target_os = "linux", windows))]
    {
        let (quit, stopped) = tokio::sync::oneshot::channel();
        // The Win32 window and its message loop must stay on the same thread.
        // On Linux, ksni uses its own blocking D-Bus service outside Tokio.
        let thread = std::thread::Builder::new()
            .name("companion-tray".into())
            .spawn(move || {
                desktop::open_browser(&url);
                match desktop::run(url) {
                    Ok(()) => _ = quit.send(()),
                    Err(error) => eprintln!("System tray unavailable: {error}"),
                }
            });
        if let Err(error) = thread {
            eprintln!("Could not start the system tray: {error}");
        } else if stopped.await.is_ok() {
            return;
        }
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    let _ = url;
    pending().await
}

/// Open the companion for the player, or tell them where to find it.
pub fn open_browser(url: &str) {
    #[cfg(any(target_os = "linux", windows))]
    desktop::open_browser(url);
    #[cfg(not(any(target_os = "linux", windows)))]
    println!("Open {url} in your browser.");
}

/// Show a startup error where there may be no console to print it to. Windows
/// only; elsewhere the error returned from `main` is enough.
pub fn show_error(message: &str) {
    #[cfg(windows)]
    desktop::show_error(message);
    #[cfg(not(windows))]
    let _ = message;
}

#[cfg(any(target_os = "linux", windows))]
mod desktop {
    use std::{error::Error, io::Cursor};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem},
    };

    pub fn open_browser(url: &str) {
        if let Err(error) = open::that_detached(url) {
            eprintln!("Could not open the browser: {error}. Open {url} manually.");
        }
    }

    #[cfg(windows)]
    pub fn show_error(message: &str) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
        };
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let text = wide(message);
        let caption = wide("Star Map Companion");
        // SAFETY: both strings are NUL-terminated UTF-16 that outlives the
        // call, and a null owner window is allowed.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                caption.as_ptr(),
                MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
            );
        }
    }

    fn icon() -> Result<Icon, Box<dyn Error>> {
        let png = include_bytes!("../assets/star-map-companion.png");
        let mut reader = png::Decoder::new(Cursor::new(png)).read_info()?;
        let mut rgba = vec![
            0;
            reader
                .output_buffer_size()
                .ok_or("Invalid tray icon size")?
        ];
        let frame = reader.next_frame(&mut rgba)?;
        Ok(Icon::from_rgba(rgba, frame.width, frame.height)?)
    }

    pub fn run(url: String) -> Result<(), Box<dyn Error>> {
        let open = MenuItem::new("Open Companion", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::with_items(&[&open, &quit])?;
        let click_url = url.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                open_browser(&click_url);
            }
        }));
        let _tray = TrayIconBuilder::new()
            .with_id(env!("CARGO_PKG_NAME"))
            .with_tooltip("Star Map Companion")
            .with_title("Star Map Companion")
            .with_menu_on_left_click(false)
            .with_menu(Box::new(menu))
            .with_icon(icon()?)
            .build()?;

        let handle = |event: MenuEvent| {
            if event.id() == open.id() {
                open_browser(&url);
            }
            event.id() == quit.id()
        };
        #[cfg(target_os = "linux")]
        while !handle(MenuEvent::receiver().recv()?) {}
        #[cfg(windows)]
        pump_messages(handle)?;
        Ok(())
    }

    #[cfg(windows)]
    fn pump_messages(quit: impl Fn(MenuEvent) -> bool) -> std::io::Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, MSG, TranslateMessage,
        };
        let mut message = MSG::default();
        loop {
            // SAFETY: message is writable, the null HWND selects this thread's
            // queue, and only successfully retrieved messages are dispatched.
            unsafe {
                match GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) {
                    -1 => return Err(std::io::Error::last_os_error()),
                    0 => return Ok(()),
                    _ => {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
            if MenuEvent::receiver().try_iter().any(&quit) {
                return Ok(());
            }
        }
    }

    #[cfg(test)]
    #[test]
    fn packaged_icon_is_rgba() {
        icon().unwrap();
    }
}
