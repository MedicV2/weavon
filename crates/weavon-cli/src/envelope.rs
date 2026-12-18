use std::fmt::Write as _;
use weavon::shared::IntoText;

use weavon::revision::Sha256Digest;
use weavon::shield::{EnvelopeMeta, UntrustedEnvelope};
use weavon::{Error, Result};

pub(crate) fn wrap(text: &str, digest: Sha256Digest, source: Option<&str>) -> Result<String> {
    let mut meta = EnvelopeMeta::unscanned(&[]).with_boundary_token(random_boundary_token()?);
    meta.source_sha256 = digest;
    if let Some(source) = source {
        meta = meta.with_source(source);
    }
    let mut wrapped = UntrustedEnvelope::wrap_text(text, meta);
    wrapped.push('\n');
    Ok(wrapped)
}

fn random_boundary_token() -> Result<String> {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).map_err(|error| {
        Error::Io(
            weavon::ast::join_text!(
                "weavon: --envelope needs random bytes, and the operating system gave none (",
                error,
                ")."
            )
            .into_text(),
        )
    })?;
    let mut token = String::with_capacity(16);
    for byte in bytes {
        let _ = write!(token, "{byte:02x}");
    }
    Ok(token)
}
