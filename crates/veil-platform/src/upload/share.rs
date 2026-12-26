//! Veil Cloud Share: links that expire, to images that the server itself need not be able to see.
//!
//! What is private is encrypted here with a key of its own, which only ever travels in the part of
//! the link after `#`. No browser sends that part to the server.

use std::borrow::Cow;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand_core::{OsRng, RngCore};
use serde::Serialize;
use veil_core::ShareMode;
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::{Content, Request, Server, Way, check, told};

/// What every encrypted share begins with.
const MAGIC: &[u8; 4] = b"VSH1";
const CIPHER: &str = "xchacha20poly1305-v1";
const NONCE_LEN: usize = 24;

pub fn upload(server: &Server<'_>, content: &Content<'_>) -> Result<String, String> {
    let config = server.config;
    let endpoint = server.endpoint()?.trim_end_matches('/');
    let address = if endpoint.ends_with("/v1/shares") {
        endpoint.to_string()
    } else {
        format!("{endpoint}/v1/shares")
    };
    let place = server.address(&address)?;
    let token = server.authorization()?.ok_or(
        "Fabrials Cloud needs a token: write in the settings which environment variable has it",
    )?;
    let has_bearer = token
        .get(..7)
        .is_some_and(|start| start.eq_ignore_ascii_case("bearer "));
    let token = if has_bearer {
        token
    } else {
        format!("Bearer {token}")
    };
    let mut headers = vec![
        ("Authorization".into(), token),
        (
            "X-Veil-Share-Mode".into(),
            config.share_mode.as_str().into(),
        ),
        (
            "X-Veil-Share-Expiry".into(),
            config.share_expiry.as_str().into(),
        ),
    ];
    let mut key = None;
    let (name, mime, body) = match config.share_mode {
        ShareMode::E2ee => {
            let (sealed, own) = encrypt(content)?;
            key = Some(own);
            headers.push(("X-Veil-Share-Cipher".into(), CIPHER.into()));
            ("share", "application/octet-stream", Cow::from(sealed))
        }
        ShareMode::Public => {
            // As much of it as a header takes.
            let name = content
                .name
                .replace(|c: char| c != ' ' && !c.is_ascii_graphic(), "_");
            headers.push(("X-Veil-Share-Filename".into(), name));
            (content.name, content.mime, Cow::from(content.bytes))
        }
    };
    let answer = (server.send)(
        place.host,
        &Request {
            address: address.clone(),
            way: Way::Post,
            headers,
            name,
            mime,
            body: &body,
        },
    )?;
    check(&answer, place.host)?;
    let link = told(&answer.body, "url")
        .ok_or_else(|| format!("{} took it and gave no link", place.host))?;
    let link = place.link(&link)?;
    Ok(match key {
        Some(key) => {
            let link = link.split('#').next().unwrap_or_default();
            format!("{link}#{}", URL_SAFE_NO_PAD.encode(key.0))
        }
        None => link,
    })
}

/// The key of one share, wiped from memory once it is in its link.
#[derive(Zeroize, ZeroizeOnDrop)]
struct Key([u8; 32]);

/// What only whoever has the link gets to know, besides the image itself.
#[derive(Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
struct Label<'a> {
    mime: Cow<'a, str>,
    filename: Cow<'a, str>,
}

/// `VSH1`, a nonce, and sealed after them the length of the label, the label and the image.
fn encrypt(content: &Content<'_>) -> Result<(Vec<u8>, Key), String> {
    let label = Label {
        mime: content.mime.into(),
        filename: content.name.into(),
    };
    let label = serde_json::to_vec(&label).map_err(|err| err.to_string())?;
    let mut plain = Vec::with_capacity(4 + label.len() + content.bytes.len());
    plain.extend((label.len() as u32).to_be_bytes());
    plain.extend(label);
    plain.extend(content.bytes);

    let mut key = Key([0; 32]);
    let mut nonce = [0; NONCE_LEN];
    OsRng.fill_bytes(&mut key.0);
    OsRng.fill_bytes(&mut nonce);
    let sealed = XChaCha20Poly1305::new((&key.0).into()).encrypt(
        XNonce::from_slice(&nonce),
        Payload {
            msg: &plain,
            aad: MAGIC,
        },
    );
    plain.zeroize();
    let sealed = sealed.map_err(|_| "the image could not be encrypted")?;
    Ok(([MAGIC, &nonce[..], &sealed].concat(), key))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::ffi::OsString;

    use veil_core::{ShareExpiry, UploadConfig, UploadProvider};

    use super::*;
    use crate::upload::Answer;

    const CONTENT: Content<'_> = Content {
        name: "private invoice.webp",
        mime: "image/webp",
        bytes: b"RIFF\0\0\0\0WEBPvp8x-private-capture",
    };

    struct Heard {
        address: String,
        headers: Vec<(String, String)>,
        mime: String,
        body: Vec<u8>,
    }

    impl Heard {
        fn header(&self, name: &str) -> Option<&str> {
            let mut headers = self.headers.iter();
            headers
                .find(|(own, _)| own == name)
                .map(|(_, value)| value.as_str())
        }
    }

    fn shared(
        config: &UploadConfig,
        token: Option<&str>,
        answer: &Answer,
    ) -> (Option<Heard>, Result<String, String>) {
        let heard = RefCell::new(None);
        let server = Server {
            config,
            variable: &|name| token.filter(|_| name == "TOKEN").map(OsString::from),
            send: &|_, request| {
                *heard.borrow_mut() = Some(Heard {
                    address: request.address.clone(),
                    headers: request.headers.clone(),
                    mime: request.mime.into(),
                    body: request.body.into(),
                });
                Ok(answer.clone())
            },
        };
        let link = server.upload(&CONTENT);
        (heard.into_inner(), link)
    }

    fn cloud(mode: ShareMode) -> UploadConfig {
        UploadConfig {
            enabled: true,
            provider: UploadProvider::FabrialsCloud,
            endpoint: "https://share.example/".into(),
            auth_header_env: "TOKEN".into(),
            share_mode: mode,
            share_expiry: ShareExpiry::BurnAfterRead,
            // What another server needed is of no use here.
            response_url_field: "files.0.url".into(),
            ..UploadConfig::default()
        }
    }

    fn stored() -> Answer {
        Answer {
            status: 201,
            body: r#"{"id":"s1","url":"https://share.example/s/s1"}"#.into(),
            ..Answer::default()
        }
    }

    /// What is in `sealed` for whoever has `link`.
    fn opened(sealed: &[u8], link: &str) -> Option<(String, String, Vec<u8>)> {
        let key = URL_SAFE_NO_PAD.decode(link.split_once('#')?.1).ok()?;
        let rest = sealed.strip_prefix(MAGIC)?;
        let (nonce, rest) = rest.split_at(NONCE_LEN);
        let cipher = XChaCha20Poly1305::new_from_slice(&key).ok()?;
        let plain = cipher
            .decrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: rest,
                    aad: MAGIC,
                },
            )
            .ok()?;
        let (len, rest) = plain.split_at(4);
        let (label, bytes) = rest.split_at(u32::from_be_bytes(len.try_into().ok()?) as usize);
        let label: Label<'_> = serde_json::from_slice(label).ok()?;
        Some((
            label.mime.into_owned(),
            label.filename.into_owned(),
            bytes.into(),
        ))
    }

    #[test]
    fn only_whoever_has_the_link_can_see_what_is_private() {
        let (heard, link) = shared(&cloud(ShareMode::E2ee), Some("t0ken"), &stored());
        let (heard, link) = (heard.unwrap(), link.unwrap());
        assert_eq!(heard.address, "https://share.example/v1/shares");
        assert_eq!(heard.mime, "application/octet-stream");
        assert_eq!(heard.header("Authorization"), Some("Bearer t0ken"));
        assert_eq!(heard.header("X-Veil-Share-Mode"), Some("e2ee"));
        assert_eq!(heard.header("X-Veil-Share-Expiry"), Some("burn_after_read"));
        assert_eq!(heard.header("X-Veil-Share-Cipher"), Some(CIPHER));

        let (address, key) = link.split_once('#').unwrap();
        assert_eq!(address, "https://share.example/s/s1");
        assert_eq!(key.len(), 43, "256 bits in base64");
        let told: Vec<_> = heard
            .headers
            .iter()
            .map(|(_, value)| value.as_str())
            .collect();
        assert!(!told.concat().contains(key) && !told.concat().contains("invoice"));
        for secret in ["invoice", "webp", "private-capture"] {
            let secret = secret.as_bytes();
            assert!(!heard.body.windows(secret.len()).any(|part| part == secret));
        }
        let (mime, name, bytes) = opened(&heard.body, &link).unwrap();
        assert_eq!((mime.as_str(), name.as_str()), (CONTENT.mime, CONTENT.name));
        assert_eq!(bytes, CONTENT.bytes);

        // Another share has another key, and neither opens what was changed on its way.
        let (_, other) = shared(&cloud(ShareMode::E2ee), Some("t0ken"), &stored());
        assert!(opened(&heard.body, &other.unwrap()).is_none());
        let mut changed = heard.body.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(opened(&changed, &link).is_none());
    }

    #[test]
    fn a_public_share_goes_as_it_is() {
        for token in ["t0ken", "Bearer t0ken", "bearer t0ken"] {
            let (heard, link) = shared(&cloud(ShareMode::Public), Some(token), &stored());
            let heard = heard.unwrap();
            assert_eq!(link.unwrap(), "https://share.example/s/s1");
            assert!(
                heard
                    .header("Authorization")
                    .unwrap()
                    .eq_ignore_ascii_case("Bearer t0ken")
            );
            assert_eq!(heard.mime, CONTENT.mime);
            assert_eq!(heard.header("X-Veil-Share-Filename"), Some(CONTENT.name));
            assert_eq!(heard.header("X-Veil-Share-Cipher"), None);
            assert_eq!(heard.body, CONTENT.bytes);
        }
    }

    #[test]
    fn no_token_or_a_wrong_one_is_told_and_nothing_is_sent() {
        for (token, reason) in [
            (None, "there is nothing in $TOKEN: "),
            (
                Some("señoría1"),
                "$TOKEN has characters that cannot be sent",
            ),
            (Some("abcdef€"), "$TOKEN has characters that cannot be sent"),
        ] {
            let (heard, link) = shared(&cloud(ShareMode::E2ee), token, &stored());
            assert!(heard.is_none());
            let told = link.unwrap_err();
            assert!(told.starts_with(reason), "{told}");
        }
        let config = UploadConfig {
            auth_header_env: String::new(),
            ..cloud(ShareMode::E2ee)
        };
        let (heard, link) = shared(&config, Some("t0ken"), &stored());
        assert!(heard.is_none());
        assert!(
            link.unwrap_err()
                .starts_with("Fabrials Cloud needs a token")
        );
    }

    #[test]
    fn a_share_that_was_refused_says_why() {
        let quota = Answer {
            status: 402,
            body: r#"{"code":"PLAN_REQUIRED","message":"Pro required for video shares"}"#.into(),
            ..Answer::default()
        };
        let (_, link) = shared(&cloud(ShareMode::Public), Some("t0ken"), &quota);
        assert_eq!(
            link.unwrap_err(),
            "share.example could not take it (Pro required for video shares)"
        );
    }
}
