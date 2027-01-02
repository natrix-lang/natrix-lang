
// ---- The system ----

/// What programs need from the operating system, apart from files. In the
/// playground, which runs them in a browser, the page provides it.
#[cfg(not(target_family = "wasm"))]
mod system {
    use std::io::{BufRead, IsTerminal, Write};
    pub use std::process::exit;
    pub use std::thread::sleep;
    pub use std::time::Instant;

    pub fn print(text: &[u8]) -> std::io::Result<()> {
        let mut stdout = std::io::stdout().lock();
        stdout.write_all(text).and_then(|_| stdout.flush())
    }

    pub fn print_error(text: &[u8]) {
        let _ = std::io::stderr().write_all(text);
    }

    pub fn is_terminal() -> bool {
        std::io::stdout().is_terminal()
    }

    pub fn read_line(line: &mut Vec<u8>) -> std::io::Result<usize> {
        std::io::stdin().lock().read_until(b'\n', line)
    }

    pub fn since_1970() -> std::time::Duration {
        std::time::UNIX_EPOCH.elapsed().unwrap_or_default()
    }

    /// `struct tm`: seconds, minutes, hours, day, month, years since 1900 and more,
    /// which differs between systems.
    fn local_parts(seconds: i64) -> Option<[i64; 16]> {
        let mut all = [0i64; 16];
        let parts = all.as_mut_ptr() as *mut i32;
        #[cfg(windows)]
        let found = {
            extern "C" {
                fn _localtime64_s(parts: *mut i32, seconds: *const i64) -> i32;
            }
            unsafe { _localtime64_s(parts, &seconds) == 0 }
        };
        #[cfg(not(windows))]
        let found = {
            extern "C" {
                fn tzset();
                fn localtime_r(seconds: *const i64, parts: *mut i32) -> *mut i32;
            }
            unsafe {
                tzset();
                !localtime_r(&seconds, parts).is_null()
            }
        };
        found.then_some(all)
    }

    /// By how many seconds local time is ahead of UTC at a time.
    pub fn zone_offset(seconds: i64) -> Option<i64> {
        let parts = local_parts(seconds)?;
        let parts = parts.as_ptr() as *const i32;
        let part = |index: usize| unsafe { *parts.add(index) as i64 };
        // The day of the year is at index 7.
        let year = part(5) + 1899;
        let days = year * 365 + year / 4 - year / 100 + year / 400 + part(7) - 719162;
        Some(((days * 24 + part(2)) * 60 + part(1)) * 60 + part(0) - seconds)
    }

    pub fn arguments() -> Vec<String> {
        std::env::args_os().map(|arg| arg.to_string_lossy().into_owned()).collect()
    }

    /// Whether a standard stream is a terminal.
    pub fn is_console(stream: i64) -> bool {
        match stream {
            0 => std::io::stdin().is_terminal(),
            1 => std::io::stdout().is_terminal(),
            2 => std::io::stderr().is_terminal(),
            _ => false,
        }
    }

    #[cfg(windows)]
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(which: u32) -> *mut u8;
        fn GetConsoleScreenBufferInfo(console: *mut u8, out: *mut i16) -> i32;
        fn GetCurrentProcess() -> *mut u8;
        fn GetProcessTimes(process: *mut u8, made: *mut u64, ended: *mut u64, system: *mut u64, user: *mut u64) -> i32;
    }

    #[cfg(windows)]
    #[link(name = "advapi32")]
    extern "system" {
        #[link_name = "SystemFunction036"]
        fn RtlGenRandom(data: *mut u8, len: u32) -> u8;
    }

    /// The columns and lines of the terminal.
    pub fn console_size() -> Option<(i64, i64)> {
        #[cfg(windows)]
        {
            // The size, the cursor, the colors, and the edges of what is visible
            let mut parts = [0i16; 11];
            let found = unsafe { GetConsoleScreenBufferInfo(GetStdHandle(-11i32 as u32), parts.as_mut_ptr()) != 0 };
            found.then(|| ((parts[7] - parts[5] + 1) as i64, (parts[8] - parts[6] + 1) as i64))
        }
        #[cfg(unix)]
        {
            extern "C" {
                fn ioctl(file: i32, request: std::ffi::c_ulong, ...) -> i32;
            }
            let request = if cfg!(target_os = "macos") { 0x4008_7468 } else { 0x5413 };
            let mut parts = [0u16; 4];
            let found = unsafe { ioctl(1, request, parts.as_mut_ptr()) == 0 } && parts[1] > 0;
            found.then(|| (parts[1] as i64, parts[0] as i64))
        }
        #[cfg(not(any(unix, windows)))]
        None
    }

    /// Fills the data with random bytes that nobody can predict.
    pub fn random(data: &mut [u8]) -> bool {
        #[cfg(windows)]
        return data.chunks_mut(1 << 20).all(|part| unsafe { RtlGenRandom(part.as_mut_ptr(), part.len() as u32) != 0 });
        #[cfg(not(windows))]
        {
            use std::io::Read;
            std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(data)).is_ok()
        }
    }

    pub fn error_text(number: i32) -> String {
        extern "C" {
            fn strerror(number: i32) -> *const std::ffi::c_char;
        }
        unsafe { std::ffi::CStr::from_ptr(strerror(number)).to_string_lossy().into_owned() }
    }

    pub fn processor_time() -> f64 {
        #[cfg(windows)]
        {
            let (mut made, mut ended, mut system, mut user) = (0, 0, 0, 0);
            unsafe { GetProcessTimes(GetCurrentProcess(), &mut made, &mut ended, &mut system, &mut user) };
            (system + user) as f64 / 1e7
        }
        #[cfg(not(windows))]
        {
            extern "C" {
                fn clock_gettime(clock: i32, out: *mut i64) -> i32;
            }
            let mut parts = [0i64; 2];
            unsafe { clock_gettime(if cfg!(target_os = "macos") { 12 } else { 2 }, parts.as_mut_ptr()) };
            parts[0] as f64 + parts[1] as f64 / 1e9
        }
    }

    pub fn zone_name(summer: bool) -> String {
        #[cfg(windows)]
        {
            #[link(name = "kernel32")]
            extern "system" {
                fn GetTimeZoneInformation(out: *mut u32) -> u32;
            }
            // The offset, a name of 32 characters, when it starts, another offset, and
            // the same for summer time.
            let mut parts = [0u32; 43];
            unsafe { GetTimeZoneInformation(parts.as_mut_ptr()) };
            let name = &parts[if summer { 22 } else { 1 }..][..16];
            let units: Vec<u16> = name.iter().flat_map(|two| [*two as u16, (two >> 16) as u16]).take_while(|unit| *unit != 0).collect();
            String::from_utf16_lossy(&units)
        }
        #[cfg(not(windows))]
        unsafe {
            extern "C" {
                static tzname: [*const std::ffi::c_char; 2];
                fn tzset();
            }
            tzset();
            std::ffi::CStr::from_ptr(tzname[summer as usize]).to_string_lossy().into_owned()
        }
    }

    pub fn is_summer(seconds: i64) -> bool {
        local_parts(seconds).is_some_and(|parts| unsafe { *(parts.as_ptr() as *const i32).add(8) > 0 })
    }
}

#[cfg(target_family = "wasm")]
mod system {
    use std::time::Duration;

    extern "C" {
        /// Prints to the output (1) or the errors (2).
        fn page_print(stream: i32, text: *const u8, len: usize);
        /// Copies at most `len` bytes of a line of input. Returns how many.
        fn page_read(text: *mut u8, len: usize) -> usize;
        fn page_exit(code: i32) -> !;
        fn page_sleep(milliseconds: f64);
        /// Milliseconds since 1970.
        fn page_time() -> f64;
        /// By how many seconds local time is ahead of UTC at a time.
        fn page_zone(seconds: f64) -> f64;
        /// Whether someone waits for each line of the output.
        fn page_live() -> bool;
    }

    /// Runs the program and returns its exit code.
    #[no_mangle]
    pub extern "C" fn page_start() -> i32 {
        let code = super::run_program();
        super::flush();
        code
    }

    /// Memory for the program's constants.
    #[no_mangle]
    pub extern "C" fn page_reserve(size: usize) -> *mut u64 {
        Box::leak(vec![0u64; size.div_ceil(8)].into_boxed_slice()).as_mut_ptr()
    }

    #[derive(Clone, Copy, PartialEq)]
    pub struct Instant(f64);

    // Times are always numbers.
    impl Eq for Instant {}

    impl PartialOrd for Instant {
        fn partial_cmp(&self, other: &Instant) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }

    impl Ord for Instant {
        fn cmp(&self, other: &Instant) -> std::cmp::Ordering {
            self.0.total_cmp(&other.0)
        }
    }

    impl Instant {
        pub fn now() -> Instant {
            Instant(unsafe { page_time() })
        }

        pub fn elapsed(self) -> Duration {
            Instant::now() - self
        }
    }

    impl std::ops::Add<Duration> for Instant {
        type Output = Instant;
        fn add(self, time: Duration) -> Instant {
            Instant(self.0 + time.as_secs_f64() * 1e3)
        }
    }

    impl std::ops::Sub for Instant {
        type Output = Duration;
        fn sub(self, other: Instant) -> Duration {
            Duration::from_secs_f64((self.0 - other.0).max(0.0) / 1e3)
        }
    }

    pub fn exit(code: i32) -> ! {
        unsafe { page_exit(code) }
    }

    pub fn sleep(time: Duration) {
        unsafe { page_sleep(time.as_secs_f64() * 1e3) }
    }

    pub fn print(text: &[u8]) -> std::io::Result<()> {
        unsafe { page_print(1, text.as_ptr(), text.len()) };
        Ok(())
    }

    pub fn print_error(text: &[u8]) {
        unsafe { page_print(2, text.as_ptr(), text.len()) }
    }

    pub fn is_terminal() -> bool {
        unsafe { page_live() }
    }
    
    pub fn read_line(line: &mut Vec<u8>) -> std::io::Result<usize> {
        let before = line.len();
        while line.len() == before || line.last() != Some(&b'\n') {
            let mut part = [0; 1024];
            match unsafe { page_read(part.as_mut_ptr(), part.len()) } {
                0 => break,
                count => line.extend_from_slice(&part[..count]),
            }
        }
        Ok(line.len() - before)
    }

    pub fn since_1970() -> Duration {
        Duration::from_secs_f64(unsafe { page_time() } / 1e3)
    }

    pub fn zone_offset(seconds: i64) -> Option<i64> {
        let offset = unsafe { page_zone(seconds as f64) };
        offset.is_finite().then_some(offset as i64)
    }

    pub fn arguments() -> Vec<String> {
        vec!["main.py".into()]
    }

    pub fn is_console(_: i64) -> bool {
        false
    }

    pub fn console_size() -> Option<(i64, i64)> {
        None
    }

    pub fn random(_: &mut [u8]) -> bool {
        false
    }

    pub fn error_text(number: i32) -> String {
        format!("Unknown error {number}")
    }

    pub fn processor_time() -> f64 {
        unsafe { page_time() / 1e3 }
    }

    pub fn zone_name(_: bool) -> String {
        "UTC".into()
    }

    pub fn is_summer(_: i64) -> bool {
        false
    }
}
