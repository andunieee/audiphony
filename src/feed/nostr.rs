//! NIP-F4 podcasts: `kind:10154` is the podcast, `kind:54` its episodes.
//!
//! Only the identifiers are read so far; `fetch` is what is missing.

use anyhow::{Context, Result, bail};
use bech32::{Bech32, primitives::decode::CheckedHrpstring};

use super::Fetched;
use crate::store::Source;

/// Reads an `npub` or `nprofile`, `None` if `input` is something else.
pub fn parse(input: &str) -> Result<Option<Source>> {
    let id = input.strip_prefix("nostr:").unwrap_or(input);
    if !id.starts_with("npub1") && !id.starts_with("nprofile1") {
        return Ok(None);
    }
    let decoded =
        CheckedHrpstring::new::<Bech32>(id).context("That nostr identifier is mistyped")?;
    let data: Vec<u8> = decoded.byte_iter().collect();
    let (pubkey, relays) = if id.starts_with("npub1") {
        (data, vec![])
    } else {
        read_profile(&data)?
    };
    if pubkey.len() != 32 {
        bail!("That nostr identifier is mistyped");
    }
    Ok(Some(Source::Nostr {
        pubkey: pubkey.iter().map(|b| format!("{b:02x}")).collect(),
        relays,
    }))
}

fn read_profile(mut data: &[u8]) -> Result<(Vec<u8>, Vec<String>)> {
    let (mut pubkey, mut relays) = (vec![], vec![]);
    while let [kind, len, rest @ ..] = data {
        let (value, rest) = rest
            .split_at_checked(*len as usize)
            .context("That nostr identifier is mistyped")?;
        match kind {
            0 => pubkey = value.to_vec(),
            1 => relays.push(String::from_utf8_lossy(value).into_owned()),
            _ => {}
        }
        data = rest;
    }
    Ok((pubkey, relays))
}

pub async fn fetch(_pubkey: &str, _relays: &[String]) -> Result<Fetched> {
    bail!("Nostr podcasts are not supported yet")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PUBKEY: &str = "3bf0c63fcb93463407af97a5e5ee64fa883d107ef9e558472c4eb9aaaefa459d";

    #[test]
    fn parses_identifiers() {
        let npub = "npub180cvv07tjdrrgpa0j7j7tmnyl2yr6yr7l8j4s3evf6u64th6gkwsyjh6w6";
        let nprofile = "nprofile1qqsrhuxx8l9ex335q7he0f09aej04zpazpl0ne2cgukyawd24mayt8gpp4mhxue69uhhytnc9e3k7mgpz4mhxue69uhkg6nzv9ejuumpv34kytnrdaksjlyr9p";
        let source = |relays: &[&str]| Source::Nostr {
            pubkey: PUBKEY.into(),
            relays: relays.iter().map(|r| r.to_string()).collect(),
        };
        assert_eq!(parse(npub).unwrap(), Some(source(&[])));
        assert_eq!(
            parse(&format!("nostr:{nprofile}")).unwrap(),
            Some(source(&["wss://r.x.com", "wss://djbas.sadkb.com"]))
        );
        assert!(parse(&npub.replace("80c", "81c")).is_err());
        assert_eq!(parse("https://a.com").unwrap(), None);
    }
}
