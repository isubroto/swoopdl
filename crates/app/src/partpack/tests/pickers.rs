//! Opt-in Windows check. Only address dialogs created by this test's own thread.
// Win32 dialog enumeration and messages require FFI, as in win32.rs.
#![allow(unsafe_code)]
use super::*;
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::HWND, System::Threading::GetCurrentThreadId, UI::WindowsAndMessaging::*,
};

unsafe extern "system" fn dialog(hwnd: HWND, slot: isize) -> i32 {
    let mut class = [0u16; 32];
    // SAFETY: EnumThreadWindows passes our stack slot for this synchronous call.
    unsafe {
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), 32);
        if String::from_utf16_lossy(&class[..len as usize]) == "#32770"
            && IsWindowVisible(hwnd) != 0
        {
            *(slot as *mut HWND) = hwnd;
            return 0;
        }
    }
    1
}

fn pick(cancel: bool, show: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    // SAFETY: the current thread remains alive until the helper has joined.
    let thread = unsafe { GetCurrentThreadId() };
    let worker = std::thread::spawn(move || {
        {
            let start = std::time::Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(100));
                let mut hwnd: HWND = null_mut();
                // SAFETY: all window handles come from the test's picker thread.
                // No global keyboard input, mouse events, or clipboard changes.
                unsafe {
                    EnumThreadWindows(thread, Some(dialog), (&mut hwnd as *mut HWND) as isize);
                    if start.elapsed() > Duration::from_secs(15) {
                        if !hwnd.is_null() {
                            PostMessageW(hwnd, WM_CLOSE, 0, 0);
                        }
                        panic!("Native file dialog did not accept the selection");
                    }
                    if hwnd.is_null() {
                        continue;
                    }
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        -20000,
                        -20000,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                    );
                    std::thread::sleep(Duration::from_millis(300));
                    PostMessageW(hwnd, WM_COMMAND, if cancel { 2 } else { 1 }, 0);
                    for _ in 0..50 {
                        std::thread::sleep(Duration::from_millis(50));
                        if IsWindow(hwnd) == 0 {
                            break;
                        }
                    }
                    if IsWindow(hwnd) == 0 {
                        break;
                    }
                }
            }
        }
    });
    let event = show();
    worker.join().unwrap();
    event
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_picker_roundtrip() {
    const CHILD: &str = "SDL_TEST_PARTPACK_RECEIVER";
    if let Some(dir) = std::env::var_os(CHILD) {
        let folder = PathBuf::from(dir);
        let picker = || rfd::FileDialog::new().set_directory(&folder);
        let path = pick(false, || {
            choose_import(picker().set_file_name("transfer.sdlpart"))
        })
        .expect("Import cancelled");
        assert_eq!(path, folder.join("transfer.sdlpart"));
        let inc = read(&path).unwrap();
        let dest = pick(false, || choose_destination(picker(), &inc).unwrap())
            .expect("Destination cancelled");
        assert_eq!(dest, folder.join("file.bin"));
        let staged = stage(inc, dest.clone(), &Copying::default()).unwrap();
        staged.commit(1, &mut Vec::new(), |_| Ok(())).unwrap();
        Download::resume(state_path(&dest), Default::default(), Options::default())
            .unwrap()
            .wait()
            .await
            .unwrap();
        return;
    }
    let server = LabServer::start(Config {
        faults: Faults {
            rate: Some(1 << 20),
            stall_at: Some(4 << 20),
            ..Default::default()
        },
        ..Default::default()
    })
    .await
    .unwrap();
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let url: Url = server.url("/gen/8M/file.bin?seed=91").parse().unwrap();
    let source = Source {
        dest: pause(&url, old.path()).await,
        url,
        referer: None,
        description: String::new(),
        torrent: None,
        session: Default::default(),
    };
    server.set_faults(Faults::default());
    // Set the native dialog's folder and name before it opens. Check the
    // returned path before allowing the exporter to create any file.
    let show = || {
        choose_export(
            rfd::FileDialog::new().set_directory(old.path()),
            &source,
            false,
        )
    };
    assert_eq!(pick(true, show), None);
    let pack = pick(false, show).expect("Export cancelled");
    assert_eq!(pack, old.path().join("file.bin.sdlpart"));
    export(&source, false, &pack, &Copying::default()).unwrap();
    fs::copy(pack, new.path().join("transfer.sdlpart")).unwrap();
    old.close().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("partpack::tests::pickers::native_picker_roundtrip")
        .env(CHILD, new.path())
        .env("SDL_DATA_DIR", new.path().join("profile"))
        .status()
        .unwrap();
    assert!(status.success());
    let mut expected = vec![0; 8 << 20];
    content::fill(91, 0, &mut expected);
    assert!(fs::read(new.path().join("file.bin")).unwrap() == expected);
}
