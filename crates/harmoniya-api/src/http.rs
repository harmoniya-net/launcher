use std::sync::OnceLock;
use std::time::Duration;

use reqwest::Client;
use tokio::runtime::{Handle, Runtime};

/// Process-wide tokio runtime. reqwest's async client requires a tokio reactor;
/// we keep one multi-thread runtime alive for the life of the process and
/// dispatch every HTTP future onto it via `Handle::spawn`.
fn runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("harmoniya-tokio")
            .build()
            .expect("build tokio runtime")
    })
}

pub fn handle() -> Handle {
    runtime().handle().clone()
}

/// What every request says it comes from: the launcher's version and the system it
/// runs on, e.g.
/// `harmoniya-launcher/0.7.7 (Linux; Void Linux Rolling Release void; x86_64; wayland; Hyprland)`
/// or `harmoniya-launcher/0.7.7 (Windows; Windows 11 Pro 10.0.26100; x86_64)`.
pub fn user_agent() -> &'static str {
    static UA: OnceLock<String> = OnceLock::new();
    UA.get_or_init(|| {
        let info = os_info::get();
        let family = match std::env::consts::OS {
            "linux" => "Linux",
            "windows" => "Windows",
            "macos" => "macOS",
            other => other,
        };
        // "Arch Linux Rolling Release", "Ubuntu 24.04 noble", "Windows 11 Pro 10.0.26100", "Mac OS 15.1.0".
        let mut system = match info.edition() {
            Some(edition) => edition.to_string(),
            None => info.os_type().to_string(),
        };
        let version = info.version().to_string();
        if version != "Unknown" {
            system = format!("{system} {version}");
        }
        if let Some(name) = info.codename() {
            system = format!("{system} {name}");
        }
        let mut parts = vec![family.to_string(), system, std::env::consts::ARCH.to_string()];
        if cfg!(target_os = "linux") {
            // Display server and desktop: what most Linux issues depend on.
            for var in ["XDG_SESSION_TYPE", "XDG_CURRENT_DESKTOP"] {
                if let Some(v) = std::env::var(var).ok().filter(|v| !v.is_empty()) {
                    parts.push(v);
                }
            }
        }
        // A header value: printable ASCII only, and no characters that would end
        // the comment early.
        let clean = |s: &str| -> String {
            s.chars()
                .map(|c| if c.is_ascii_graphic() && !"();\\".contains(c) || c == ' ' { c } else { '_' })
                .collect::<String>()
                .trim()
                .to_string()
        };
        let parts: Vec<String> = parts.iter().map(|p| clean(p)).filter(|p| !p.is_empty()).collect();
        format!("harmoniya-launcher/{} ({})", env!("CARGO_PKG_VERSION"), parts.join("; "))
    })
}

/// Process-wide async HTTP client. Connection pool is reused across calls.
pub fn client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        let _guard = runtime().enter();
        Client::builder()
            .user_agent(user_agent())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            // Trust the union of the bundled Mozilla roots and the OS
            // certificate store. Native roots cover machines behind an
            // AV/corporate-proxy TLS interceptor (whose root is only in the OS
            // store); webpki roots are the fallback if the OS store fails to
            // load. See the `reqwest` features note in the workspace Cargo.toml.
            .tls_built_in_webpki_certs(true)
            .tls_built_in_native_certs(true)
            .build()
            .expect("reqwest build")
    })
}

/// Run a reqwest future on the tokio runtime, then resume on the caller's executor.
/// Use this from `cx.spawn` blocks so reqwest's async IO has a tokio reactor.
/// A join error means the task panicked or the runtime was dropped — both fatal.
pub async fn on_tokio<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    handle().spawn(fut).await.expect("tokio task failed (panic or runtime gone)")
}

/// Like [`on_tokio`], but dropping the returned future aborts the tokio task
/// (a plain `JoinHandle` detaches it instead). For long-running work the caller
/// may cancel, such as polling for a sign-in approval.
pub async fn on_tokio_abortable<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);
    impl<T> Drop for AbortOnDrop<T> {
        fn drop(&mut self) {
            self.0.abort();
        }
    }

    let mut task = AbortOnDrop(handle().spawn(fut));
    (&mut task.0).await.expect("tokio task failed (panic or runtime gone)")
}

/// GET `url` from a plain thread (not the tokio runtime, e.g. a GPUI background
/// task) and return its body, refusing bodies over `max_bytes`.
pub fn get_bytes_blocking(url: &str, max_bytes: u64) -> anyhow::Result<Vec<u8>> {
    let url = url.to_string();
    handle().block_on(async move {
        let mut resp = client().get(&url).send().await?.error_for_status()?;
        if resp.content_length().is_some_and(|n| n > max_bytes) {
            anyhow::bail!("{url}: larger than {max_bytes} bytes");
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await? {
            body.extend_from_slice(&chunk);
            if body.len() as u64 > max_bytes {
                anyhow::bail!("{url}: larger than {max_bytes} bytes");
            }
        }
        Ok(body)
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn user_agent_is_a_header_value() {
        let ua = super::user_agent();
        println!("{ua}");
        assert!(ua.starts_with(concat!("harmoniya-launcher/", env!("CARGO_PKG_VERSION"), " (")));
        assert!(reqwest::header::HeaderValue::from_str(ua).is_ok());
    }
}
