use anyhow::{Context as _, Result, bail, ensure};
use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};
use prost::Message as _;
use std::{
    ffi::{c_char, c_void},
    fs,
    io::Read as _,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::{
    Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    },
    w,
};

const APP_ID: &str = "1422450";
const WORKER_FLAG: &str = "--steam-lookup";
const RESULT_PREFIX: &str = "Multiviewer Steam result: ";
const PROTOBUF: u32 = 1 << 31;
const CLIENT_HELLO: u32 = 4006;
const CLIENT_WELCOME: u32 = 4004;
const SPECTATE_LOBBY: u32 = 9109;
const SPECTATE_REPLY: u32 = 9110;
const SOURCE_2: u32 = 1;
const STEAM_PLATFORM: u32 = 1;
static STEAM_SESSION: Mutex<()> = Mutex::new(());

// Subset of Valve's GC protocol used by the local Steam connection.
#[derive(prost::Message)]
struct Hello {
    #[prost(uint32, tag = "1")]
    version: u32,
    #[prost(uint32, tag = "7")]
    engine: u32,
}

#[derive(prost::Message)]
struct Header {
    #[prost(fixed64, optional, tag = "10")]
    job_source: Option<u64>,
    #[prost(fixed64, optional, tag = "11")]
    job_target: Option<u64>,
}

#[derive(prost::Message)]
struct SpectateLobby {
    #[prost(uint32, tag = "3")]
    client_version: u32,
    #[prost(uint32, tag = "4")]
    platform: u32,
    #[prost(uint64, tag = "5")]
    match_id: u64,
}

#[derive(prost::Message)]
struct SpectateReply {
    #[prost(message, optional, tag = "1")]
    result: Option<SpectateResult>,
}

#[derive(prost::Message)]
struct SpectateResult {
    #[prost(uint32, tag = "1")]
    code: u32,
    #[prost(string, tag = "8")]
    broadcast_url: String,
}

pub(super) fn broadcast_url(match_id: u64, stop: &AtomicBool) -> Result<Option<String>> {
    let _guard = STEAM_SESSION
        .lock()
        .map_err(|_| anyhow::anyhow!("Could not open the Steam session."))?;
    if stop.load(Ordering::Relaxed) {
        return Ok(None);
    }

    // Keep Steam's App ID and SDK state confined to the resolving process.
    let mut worker = Command::new(std::env::current_exe()?)
        .arg(WORKER_FLAG)
        .arg(match_id.to_string())
        .env("SteamAppId", APP_ID)
        .env("SteamGameId", APP_ID)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Could not start Steam match lookup.")?;
    // Drain stdout in a background reader so verbose Steam SDK output cannot
    // fill the OS pipe buffer and deadlock try_wait().
    let stdout_pipe = worker.stdout.take();
    let stdout_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut out) = stdout_pipe {
            let _ = out.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(22);
    while worker.try_wait()?.is_none() {
        let cancelled = stop.load(Ordering::Relaxed);
        if cancelled || Instant::now() >= deadline {
            let _ = worker.kill();
            let _ = worker.wait();
            let _ = stdout_reader.join();
            if cancelled {
                return Ok(None);
            }
            bail!("Steam match lookup timed out. Press Enter to retry.");
        }
        thread::sleep(Duration::from_millis(40));
    }

    let _ = worker.wait()?;
    let stdout_bytes = stdout_reader.join().unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let reply = stdout
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(RESULT_PREFIX))
        .context("Steam match lookup closed without a result.")?;
    let result: Result<String, String> = serde_json::from_str(reply)?;
    result.map(Some).map_err(anyhow::Error::msg)
}

pub(crate) fn run_lookup_worker() -> Option<ExitCode> {
    let mut arguments = std::env::args().skip(1);
    if arguments.next().as_deref() != Some(WORKER_FLAG) {
        return None;
    }
    let result = arguments
        .next()
        .and_then(|id| id.parse::<u64>().ok())
        .filter(|&id| id > 0)
        .context("Match ID must be a positive number.")
        .and_then(lookup_url)
        .map_err(|error| error.to_string());
    match serde_json::to_string(&result) {
        Ok(reply) => {
            println!("{RESULT_PREFIX}{reply}");
            Some(ExitCode::SUCCESS)
        }
        Err(_) => Some(ExitCode::FAILURE),
    }
}

fn lookup_url(match_id: u64) -> Result<String> {
    let game = find_deadlock().context("Install Deadlock in Steam to look up a match.")?;
    let version =
        client_version(&game).context("Could not read the installed Deadlock version.")?;
    let steam = Steam::open(&game.join("game/bin/win64/steam_api64.dll"))?;
    let stop = AtomicBool::new(false);

    let mut welcome = false;
    for _ in 0..5 {
        steam.send(
            CLIENT_HELLO,
            None,
            Hello {
                version,
                engine: SOURCE_2,
            },
        )?;
        if steam
            .receive(CLIENT_WELCOME, None, Duration::from_millis(1500), &stop)?
            .is_some()
        {
            welcome = true;
            break;
        }
    }
    ensure!(
        welcome,
        "Steam did not connect to the Deadlock coordinator. Press Enter to retry."
    );

    let job = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as u64;
    steam.send(
        SPECTATE_LOBBY,
        Some(job),
        SpectateLobby {
            client_version: version,
            platform: STEAM_PLATFORM,
            match_id,
        },
    )?;
    let response = steam.receive(SPECTATE_REPLY, Some(job), Duration::from_secs(8), &stop)?;
    let response = response.with_context(|| {
        format!("Steam did not respond for match {match_id}. Press Enter to retry.")
    })?;
    let result = SpectateReply::decode(response.as_slice())
        .context("Steam returned an unreadable match response.")?
        .result
        .context("Steam returned an empty match response.")?;
    match result.code {
        1 if !result.broadcast_url.is_empty() => Ok(result.broadcast_url),
        1 | 5 => bail!("No live broadcast found for match {match_id}."),
        2 | 6 | 7 | 8 | 10 => bail!(
            "Steam did not allow spectating match {match_id} (result {}).",
            result.code
        ),
        11 => bail!("Update Deadlock in Steam to look up this match."),
        code => bail!("Steam could not open match {match_id} (result {code})."),
    }
}

pub(crate) fn find_deadlock() -> Result<PathBuf> {
    let root = steam_path()?;
    let libraries = fs::read_to_string(root.join("steamapps/libraryfolders.vdf"))
        .or_else(|_| fs::read_to_string(root.join("config/libraryfolders.vdf")))
        .unwrap_or_default();
    std::iter::once(root)
        .chain(
            libraries
                .lines()
                .filter_map(|line| vdf_value(line, "path"))
                .map(PathBuf::from),
        )
        .find_map(|library| {
            let manifest =
                fs::read_to_string(library.join("steamapps/appmanifest_1422450.acf")).ok()?;
            let directory = manifest
                .lines()
                .find_map(|line| vdf_value(line, "installdir"))?;
            let game = library.join("steamapps/common").join(directory);
            game.join("game/bin/win64/steam_api64.dll")
                .is_file()
                .then_some(game)
        })
        .context("Deadlock is absent from the Steam library manifests")
}

fn vdf_value(line: &str, key: &str) -> Option<String> {
    let (name, value) = line.trim().strip_prefix('"')?.split_once('"')?;
    name.eq_ignore_ascii_case(key).then_some(())?;
    Some(
        value
            .trim()
            .strip_prefix('"')?
            .strip_suffix('"')?
            .replace(r"\\", r"\"),
    )
}

fn read_reg_path(root: HKEY, subkey: *const u16, value: *const u16) -> Result<PathBuf> {
    let mut path = vec![0u16; 32_768];
    let mut bytes = (path.len() * size_of::<u16>()) as u32;
    // RegGetValueW writes a terminated UTF-16 string within the supplied byte count.
    let result = unsafe {
        RegGetValueW(
            root,
            subkey,
            value,
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            path.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if result != 0 {
        return Err(std::io::Error::from_raw_os_error(result as i32)).context("Reading SteamPath");
    }
    let path = &path[..(bytes as usize / size_of::<u16>()).saturating_sub(1)];
    Ok(PathBuf::from(String::from_utf16(path)?))
}

fn steam_path() -> Result<PathBuf> {
    read_reg_path(
        HKEY_CURRENT_USER,
        w!("Software\\Valve\\Steam"),
        w!("SteamPath"),
    )
    .or_else(|_| {
        read_reg_path(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\WOW6432Node\\Valve\\Steam"),
            w!("InstallPath"),
        )
    })
    .or_else(|_| {
        read_reg_path(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Valve\\Steam"),
            w!("InstallPath"),
        )
    })
}

fn client_version(game: &Path) -> Result<u32> {
    let metadata = fs::read_to_string(game.join("game/citadel/steam.inf"))?;
    let value = metadata
        .lines()
        .find_map(|line| line.trim().strip_prefix("ClientVersion="))
        .context("steam.inf has no ClientVersion")?;
    Ok(value.trim().parse()?)
}

#[repr(C)]
struct Coordinator {
    methods: *const CoordinatorMethods,
}

#[repr(C)]
struct CoordinatorMethods {
    send_message: unsafe extern "C" fn(*mut Coordinator, u32, *const u8, u32) -> i32,
    is_message_available: unsafe extern "C" fn(*mut Coordinator, *mut u32) -> bool,
    retrieve_message:
        unsafe extern "C" fn(*mut Coordinator, *mut u32, *mut u8, u32, *mut u32) -> i32,
}

type VoidCall = unsafe extern "C" fn();

struct Steam {
    _library: Library,
    shutdown: VoidCall,
    run_callbacks: VoidCall,
    coordinator: *mut Coordinator,
}

impl Steam {
    fn open(path: &Path) -> Result<Self> {
        type Init = unsafe extern "C" fn() -> bool;
        type Client = unsafe extern "C" fn() -> *mut c_void;
        type Handle = unsafe extern "C" fn() -> i32;
        type Generic =
            unsafe extern "C" fn(*mut c_void, i32, i32, *const c_char) -> *mut Coordinator;

        // The absolute DLL path is resolved from the installed Steam library. Only
        // its directory and System32 are searched for dependencies.
        let library = unsafe {
            Library::load_with_flags(
                path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .context("Could not load the Steam runtime installed with Deadlock.")?;
        let (init, shutdown, run_callbacks, client, user, pipe, generic) = unsafe {
            (
                *library.get::<Init>(b"SteamAPI_InitSafe\0")?,
                *library.get::<VoidCall>(b"SteamAPI_Shutdown\0")?,
                *library.get::<VoidCall>(b"SteamAPI_RunCallbacks\0")?,
                *library.get::<Client>(b"SteamClient\0")?,
                *library.get::<Handle>(b"SteamAPI_GetHSteamUser\0")?,
                *library.get::<Handle>(b"SteamAPI_GetHSteamPipe\0")?,
                *library.get::<Generic>(b"SteamAPI_ISteamClient_GetISteamGenericInterface\0")?,
            )
        };
        unsafe {
            ensure!(
                init(),
                "Open Steam and sign in to a Steam account with access to Deadlock."
            );
        }

        let mut steam = Self {
            _library: library,
            shutdown,
            run_callbacks,
            coordinator: ptr::null_mut(),
        };
        // Steam owns the interface for the life of this initialized connection.
        unsafe {
            let client = client();
            ensure!(
                !client.is_null(),
                "Steam did not provide a client connection."
            );
            steam.coordinator =
                generic(client, user(), pipe(), c"SteamGameCoordinator001".as_ptr());
            ensure!(
                !steam.coordinator.is_null(),
                "Steam did not provide the Deadlock coordinator."
            );
        }
        Ok(steam)
    }

    fn send(&self, message_type: u32, job: Option<u64>, body: impl prost::Message) -> Result<()> {
        let wire_type = message_type | PROTOBUF;
        let header = Header {
            job_source: job,
            job_target: None,
        }
        .encode_to_vec();
        let mut message = Vec::with_capacity(8 + header.len() + body.encoded_len());
        message.extend_from_slice(&wire_type.to_le_bytes());
        message.extend_from_slice(&(header.len() as u32).to_le_bytes());
        message.extend_from_slice(&header);
        body.encode(&mut message)?;
        let result = unsafe {
            ((*(*self.coordinator).methods).send_message)(
                self.coordinator,
                wire_type,
                message.as_ptr(),
                message.len().try_into()?,
            )
        };
        ensure!(
            result == 0,
            "Steam rejected the coordinator request (result {result})."
        );
        Ok(())
    }

    fn receive(
        &self,
        expected: u32,
        job: Option<u64>,
        timeout: Duration,
        stop: &AtomicBool,
    ) -> Result<Option<Vec<u8>>> {
        let deadline = Instant::now() + timeout;
        let mut bytes = Vec::new();
        while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
            let mut size = 0;
            let available = unsafe {
                (self.run_callbacks)();
                ((*(*self.coordinator).methods).is_message_available)(self.coordinator, &mut size)
            };
            if !available {
                thread::sleep(Duration::from_millis(30));
                continue;
            }
            ensure!(
                size <= 8 * 1024 * 1024,
                "Steam returned an oversized coordinator message."
            );
            bytes.resize(size as usize, 0);
            let mut message_type = 0;
            let mut received = 0;
            let result = unsafe {
                ((*(*self.coordinator).methods).retrieve_message)(
                    self.coordinator,
                    &mut message_type,
                    bytes.as_mut_ptr(),
                    size,
                    &mut received,
                )
            };
            if result != 0 || message_type != expected | PROTOBUF {
                continue;
            }
            let message = bytes
                .get(..received as usize)
                .context("Invalid Steam message size")?;
            let prefix = message.get(..8).context("Truncated Steam message prefix")?;
            let header_len = u32::from_le_bytes(prefix[4..8].try_into()?) as usize;
            let header_end = 8 + header_len;
            let header = message
                .get(8..header_end)
                .context("Truncated Steam message header")?;
            if job.is_none() || Header::decode(header)?.job_target == job {
                return Ok(Some(message[header_end..].to_vec()));
            }
        }
        Ok(None)
    }
}

impl Drop for Steam {
    fn drop(&mut self) {
        unsafe { (self.shutdown)() }
    }
}
