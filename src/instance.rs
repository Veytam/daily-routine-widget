use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const LOCK_WAIT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(200);

fn lock_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("daily-routine-widget.lock")
}

fn try_flock(file: &File) -> bool {
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

fn send_signal(pid: i32, sig: i32) {
    if pid > 1 {
        unsafe { libc::kill(pid, sig) };
    }
}

pub fn acquire_or_replace() {
    let path = lock_path();
    let Ok(mut file) = OpenOptions::new().read(true).write(true).create(true).open(&path)
    else {
        return;
    };

    if !try_flock(&file) {
        let mut pid_text = String::new();
        let _ = file.read_to_string(&mut pid_text);
        let old_pid: Option<i32> = pid_text.trim().parse().ok();

        if let Some(pid) = old_pid {
            send_signal(pid, libc::SIGTERM);
        }
        let deadline = Instant::now() + LOCK_WAIT;
        while !try_flock(&file) {
            if Instant::now() >= deadline {
                if let Some(pid) = old_pid {
                    send_signal(pid, libc::SIGKILL);
                }
                std::thread::sleep(Duration::from_millis(500));
                if !try_flock(&file) {
                    eprintln!("daily-routine-widget: не удалось перехватить замок у PID {old_pid:?}, выходим");
                    std::process::exit(1);
                }
                break;
            }
            std::thread::sleep(POLL);
        }
    }

    let _ = file.set_len(0);
    let _ = file.seek(SeekFrom::Start(0));
    let _ = write!(file, "{}", std::process::id());
    std::mem::forget(file);
}
