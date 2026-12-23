//! Connects the shared code to Android. The Kotlin side is in `android/`.
//!
//! The screens and the watcher run in separate processes of one app, and talk
//! through files as the two desktop programs do.
#![cfg(target_os = "android")]
use fortinet_core::crash::{self, Crash};
use fortinet_core::credentials::{Secrets, use_store};
use fortinet_core::log::Part;
use fortinet_core::net::phone::{self, Networks};
use fortinet_core::store::{APP_DIR, State, Store, duration, now};
use fortinet_core::wake;
use fortinet_watcher::watch;
use jni::errors::{Error, ThrowRuntimeExAndDefault};
use jni::objects::{Global, JClass, JObject, JString, JValue};
use jni::strings::JNIStr;
use jni::sys::{jboolean, jlong};
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use std::sync::OnceLock;

/// The Kotlin object `Native`. Looked up once, because threads started here
/// can't find the app's own classes.
static NATIVE: OnceLock<Global<JClass<'static>>> = OnceLock::new();

/// Calls a function on `Native` that takes texts and returns a text or null.
fn call(name: &JNIStr, args: [Option<&str>; 2]) -> Result<Option<String>, String> {
    let vm = JavaVM::singleton().map_err(|e| e.to_string())?;
    vm.attach_current_thread(|env| -> Result<_, Error> {
        let class = NATIVE.get().ok_or(Error::NullPtr("Native"))?;
        let [a, b] = args.map(|t| t.map(|t| env.new_string(t)).transpose());
        let (a, b) = (a?.unwrap_or_default(), b?.unwrap_or_default());
        let result = env
            .call_static_method(
                class,
                name,
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(&a), JValue::Object(&b)],
            )?
            .l()?;
        if result.is_null() {
            return Ok(None);
        }
        env.cast_local::<JString>(result)?.try_to_string(env).map(Some)
    })
    .map_err(|e| e.to_string())
}

/// For functions that return null, or what went wrong.
fn done(result: Result<Option<String>, String>) -> Result<(), String> {
    result?.map_or(Ok(()), Err)
}

struct KeyStore;

impl Secrets for KeyStore {
    fn load(&self, key: &str) -> Result<Option<String>, String> {
        // `=` comes before a password and `!` before an error.
        match call(jni_str!("loadSecret"), [Some(key), None])? {
            None => Ok(None),
            Some(t) => t.strip_prefix('=').map(|p| Some(p.to_string())).ok_or(t.trim_start_matches('!').to_string()),
        }
    }
    fn save(&self, key: &str, password: &str) -> Result<(), String> {
        done(call(jni_str!("saveSecret"), [Some(key), Some(password)]))
    }
    fn delete(&self, key: &str) -> Result<(), String> {
        done(call(jni_str!("deleteSecret"), [Some(key), None]))
    }
}

fn start_service() -> Result<(), String> {
    done(call(jni_str!("startService"), [None, None]))
}

struct Phone;

impl watch::Host for Phone {
    fn notify(&self, title: &str, text: &str) -> Result<(), String> {
        done(call(jni_str!("alert"), [Some(title), Some(text)]))
    }
    /// Android doesn't let services open a window, so the notification opens it.
    fn open_window(&self) {}
    fn status(&self, s: &State) {
        let text = match s.status.as_str() {
            "online" => match s.expires_at.filter(|e| *e > now()) {
                Some(e) => format!("Online. Next login in about {}.", duration((e - now()).max(60))),
                None => "Online".into(),
            },
            "no wifi" => "Waiting for your Wi-Fi".into(),
            "offline" => "Offline. Trying again by itself.".into(),
            "paused" => "Paused".into(),
            _ => "Needs your attention".into(),
        };
        let _ = call(jni_str!("status"), [Some(&text), Some(&s.status)]);
    }
}

/// Runs first in both processes. `screens` is true in the one with the window.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_laughingparrot_fortinetautologin_Native_start<'a>(
    mut env: EnvUnowned<'a>,
    class: JClass<'a>,
    context: JObject<'a>,
    dir: JString<'a>,
    screens: jboolean,
) {
    env.with_env(|env| -> Result<(), Error> {
        let _ = APP_DIR.set(dir.try_to_string(env)?.into());
        let _ = NATIVE.set(env.new_global_ref(class)?);
        if let Ok(s) = Store::open() {
            crash::catch(&s.dir, if screens { "window" } else { "watcher" });
        }
        use_store(Box::new(KeyStore));
        rustls_platform_verifier::android::init_with_env(env, context)?;
        if screens {
            let _ = fortinet_ui::watcher::START.set(start_service);
            let _ = fortinet_ui::watcher::OPEN.set(|link| done(call(jni_str!("openLink"), [Some(link), None])));
            let _ = fortinet_ui::watcher::BARS.set(|dark| {
                let _ = call(jni_str!("colorBars"), [Some(if dark { "true" } else { "false" }), None]);
            });
            // Requests must not start a watcher the user has turned off.
            wake::forward_to(|| {
                if Store::open().is_ok_and(|s| s.watcher_running()) {
                    let _ = start_service();
                }
            });
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Watches until asked to stop. Returns null, or what went wrong.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_laughingparrot_fortinetautologin_Native_run<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
) -> JString<'a> {
    env.with_env(|env: &mut Env<'a>| -> Result<JString<'a>, Error> {
        match Store::open().and_then(|s| watch::run(s, &Phone)) {
            Ok(()) => Ok(JString::default()),
            Err(e) => env.new_string(e),
        }
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_laughingparrot_fortinetautologin_Native_wake<'a>(
    _: EnvUnowned<'a>,
    _: JClass<'a>,
    check: jboolean,
) {
    if check { wake::check_early() } else { wake::wake_here() }
}

/// A crash that Java or Android noticed.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_laughingparrot_fortinetautologin_Native_crash<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    kind: JString<'a>,
    program: JString<'a>,
    time: jlong,
    message: JString<'a>,
    place: JString<'a>,
    trace: JString<'a>,
) {
    env.with_env(|env| -> Result<(), Error> {
        let text = |t: JString| t.try_to_string(env);
        let c = Crash { kind: text(kind)?, program: text(program)?, time: time as u64, message: text(message)?, place: text(place)?, trace: text(trace)?, ..Crash::default() };
        if let Ok(s) = Store::open()
            // Rust writes its own file just before Android ends the process, but
            // only Java knows of its own crashes.
            && (c.kind == "panic" || !crash::all(&s.dir).iter().any(|o| o.program == c.program && o.time.abs_diff(c.time) < 10))
        {
            crash::save(&s.dir, c);
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_laughingparrot_fortinetautologin_Native_note<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    text: JString<'a>,
) {
    env.with_env(|env| -> Result<(), Error> {
        let text = text.try_to_string(env)?;
        if let Ok(s) = Store::open() {
            s.info(Part::App, &text);
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Android's current networks. `wifi` is 0 without one.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_laughingparrot_fortinetautologin_Native_network<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    wifi: jlong,
    captive: jboolean,
    place: JString<'a>,
    vpn: JString<'a>,
) {
    env.with_env(|env| -> Result<(), Error> {
        let text = |t: JString| if t.is_null() { Ok(None) } else { t.try_to_string(env).map(Some) };
        phone::set(Networks {
            wifi: (wifi != 0).then_some(wifi as u64),
            captive,
            place: text(place)?,
            vpn: text(vpn)?,
        });
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Runs the window. Android calls this for each new activity.
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    // `run` reports its own mistakes.
    if let Err(e) = slint::android::init(app).map_err(|e| e.to_string()).and_then(|()| fortinet_ui::run())
        && let Ok(s) = Store::open()
    {
        s.error(Part::Window, &e);
    }
    // Slint can start only once in a process. The watcher has its own process,
    // so ending this one lets the next window start fresh. A normal exit would
    // clean up what Android's drawing threads still use, and crash.
    // SAFETY: nothing is left to save; files are complete as soon as they're written.
    unsafe { libc::_exit(0) }
}
