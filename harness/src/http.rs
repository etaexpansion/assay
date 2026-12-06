//! Downloads over HTTP and HTTPS.

use std::fs::File;
use std::path::Path;

/// The client name sent with a request for an answer.
pub const AGENT: &str = concat!("assay/", env!("CARGO_PKG_VERSION"));

const LARGEST: u64 = 1 << 27;

/// Fetches `url` and returns what the server answered.
///
/// # Errors
///
/// Returns a message when the server cannot be reached or answers with an
/// error status.
pub fn get(url: &str) -> Result<Vec<u8>, String> {
    ureq::get(url)
        .header("User-Agent", AGENT)
        .call()
        .and_then(|response| {
            let body = response.into_body().into_with_config();
            body.limit(LARGEST).read_to_vec()
        })
        .map_err(|error| format!("cannot download `{url}`: {error}"))
}

/// Downloads `url` into the file `to`. The file appears only once the whole
/// download has arrived.
///
/// # Errors
///
/// Returns a message when the server cannot be reached, answers with an
/// error status, or the file cannot be written.
pub fn download(url: &str, to: &Path) -> Result<(), String> {
    let partial = to.with_extension("partial");
    let fetched = ureq::get(url)
        .call()
        .map_err(|error| error.to_string())
        .and_then(|response| {
            let mut body = response.into_body().into_reader();
            std::fs::create_dir_all(to.parent().unwrap_or(Path::new(".")))
                .and_then(|()| File::create(&partial))
                .and_then(|mut file| std::io::copy(&mut body, &mut file))
                .and_then(|_| std::fs::rename(&partial, to))
                .map_err(|error| format!("cannot write `{}`: {error}", to.display()))
        });
    fetched.map_err(|error| format!("cannot download `{url}`: {error}"))
}
