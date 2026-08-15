#[cfg(target_os = "macos")]
mod imp {
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct Menubar {
        _tray: TrayIcon,
    }

    impl Menubar {
        pub fn spawn() -> Option<Self> {
            let tray = TrayIconBuilder::new()
                .with_icon(build_icon())
                .with_icon_as_template(true)
                .with_tooltip("daily-routine-widget")
                .build()
                .ok()?;
            Some(Self { _tray: tray })
        }

        pub fn poll_click(&self) -> bool {
            matches!(
                TrayIconEvent::receiver().try_recv(),
                Ok(TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                })
            )
        }
    }

    fn build_icon() -> Icon {
        const W: u32 = 22;
        const H: u32 = 22;
        let a: (f32, f32) = (0.28 * W as f32, 0.55 * H as f32);
        let b: (f32, f32) = (0.44 * W as f32, 0.74 * H as f32);
        let c: (f32, f32) = (0.78 * W as f32, 0.26 * H as f32);
        let stroke = 2.6_f32;

        let mut buf = vec![0u8; (W * H * 4) as usize];
        for y in 0..H {
            for x in 0..W {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let d = dist_to_segment(px, py, a, b).min(dist_to_segment(px, py, b, c));
                let alpha = (stroke * 0.5 + 0.6 - d).clamp(0.0, 1.0);
                let idx = ((y * W + x) * 4) as usize;
                buf[idx] = 0;
                buf[idx + 1] = 0;
                buf[idx + 2] = 0;
                buf[idx + 3] = (alpha * 255.0) as u8;
            }
        }
        Icon::from_rgba(buf, W, H).expect("valid tray icon buffer")
    }

    fn dist_to_segment(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
        let (ax, ay) = a;
        let (bx, by) = b;
        let (abx, aby) = (bx - ax, by - ay);
        let len_sq = abx * abx + aby * aby;
        let t = if len_sq > 0.0 {
            (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (cx, cy) = (ax + abx * t, ay + aby * t);
        ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub struct Menubar;

    impl Menubar {
        pub fn spawn() -> Option<Self> {
            None
        }

        pub fn poll_click(&self) -> bool {
            false
        }
    }
}

pub use imp::Menubar;
