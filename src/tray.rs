use std::future::pending;

/// Resolve only when the player chooses Quit. A missing desktop or failed
/// status notifier must not shut down a working browser or phone session.
/// After an update restart the player's page is already open, so `open_page` is false.
pub async fn run(url: String, open_page: bool) {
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
                if open_page {
                    desktop::open_browser(&url);
                }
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
    let _ = (url, open_page);
    pending().await
}

/// Take the icon down before the program is replaced. Windows would keep
/// showing a dead one, and on Linux the new process reuses its D-Bus name.
pub fn close() {
    #[cfg(any(target_os = "linux", windows))]
    desktop::close();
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
    use std::{
        error::Error,
        io::Cursor,
        sync::{Mutex, PoisonError, mpsc},
        time::Duration,
    };
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem},
    };

    /// How to end the icon's loop from another thread, and a channel that
    /// disconnects once the icon is gone.
    type Closer = (Box<dyn Fn() + Send>, mpsc::Receiver<()>);
    static CLOSER: Mutex<Option<Closer>> = Mutex::new(None);

    pub fn close() {
        let closer = CLOSER.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some((end, gone)) = closer {
            end();
            let _ = gone.recv_timeout(Duration::from_secs(1));
        }
    }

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
        // Declared before the icon, so it is dropped after it.
        let (_showing, gone) = mpsc::channel::<()>();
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
        let closer = |end| {
            *CLOSER.lock().unwrap_or_else(PoisonError::into_inner) = Some((end, gone));
        };
        #[cfg(target_os = "linux")]
        {
            let (events, inbox) = mpsc::channel();
            let end = events.clone();
            closer(Box::new(move || _ = end.send(None)));
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event| {
                _ = events.send(Some(event));
            })));
            while let Some(event) = inbox.recv()? {
                if handle(event) {
                    break;
                }
            }
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::{
                System::Threading::GetCurrentThreadId,
                UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT},
            };
            // SAFETY: neither call takes a pointer.
            let thread = unsafe { GetCurrentThreadId() };
            closer(Box::new(move || {
                unsafe { PostThreadMessageW(thread, WM_QUIT, 0, 0) };
            }));
            pump_messages(handle)?;
        }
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
