use super::*;
use crate::mail::{watch, ScanEntry};
use anyhow::{bail, Context};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::de::DeserializeOwned;
use std::{
    io::{self, BufRead, BufReader},
    time::Duration,
};
const FRAGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub(crate) struct Client {
    base: String,
    agent: ureq::Agent,
}

impl Client {
    pub(crate) fn new(base: &str) -> Result<Self> {
        let uri: ureq::http::Uri = base.parse().context("invalid AgentMail HTTP URL")?;
        let host = uri.host().unwrap_or_default();
        let authority = uri.authority().map_or("", |a| a.as_str());
        ensure!(
            uri.scheme_str() == Some("http")
                && !host.is_empty()
                && !base.contains(['@', '?', '#'])
                && (host == authority || uri.port_u16().is_some()),
            "expected an http:// AgentMail service URL without credentials, query or fragment"
        );
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            agent,
        })
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn post<T: DeserializeOwned>(&self, path: &str, request: impl Serialize) -> Result<T> {
        let response = self
            .agent
            .post(self.endpoint(path))
            .send_json(request)
            .with_context(|| {
                format!("AgentMail HTTP transport failure on {path}; outcome may be unknown")
            })?;
        let mut response = check_response(response, path)?;
        serde_json::from_reader(BufReader::new(response.body_mut().as_reader())).with_context(
            || format!("invalid AgentMail HTTP response on {path}; outcome may be unknown"),
        )
    }
}

impl MailStore for Client {
    fn watch(&self, recipient: &str) -> Result<()> {
        let response = self
            .agent
            .get(self.endpoint(WATCH))
            .query("recipient", recipient)
            .header("Accept", "text/event-stream")
            .config()
            .timeout_global(None)
            .timeout_per_read(Some(Duration::from_secs(60)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .build()
            .call()
            .context("opening AgentMail HTTP watch")?;
        let mut response = check_response(response, WATCH)?;
        ensure!(
            response
                .headers()
                .get("content-type")
                .and_then(|header| header.to_str().ok())
                .is_some_and(|ty| ty
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .eq_ignore_ascii_case("text/event-stream")),
            "AgentMail HTTP watch expected text/event-stream"
        );

        let mut output = io::stdout().lock();
        stream_events(BufReader::new(response.body_mut().as_reader()), |event| {
            ensure!(
                event
                    .added
                    .iter()
                    .all(|header| header.recipient == recipient),
                "AgentMail HTTP watch received headers for a different recipient"
            );
            watch::write_change(&mut output, &ScanEntry::from_event(self, event))
        })?;
        // Let the host's watcher supervisor back off and open a fresh snapshot.
        bail!("AgentMail HTTP watch disconnected")
    }

    fn address(&self, recipient: &str) -> String {
        format!("{}#{}", self.base, utf8_percent_encode(recipient, FRAGMENT))
    }

    fn deliver(&self, recipient: &str, msg: &Message) -> Result<()> {
        self.post(
            DELIVER,
            Deliver {
                recipient: recipient.to_owned(),
                message: msg,
            },
        )
    }

    fn unread(&self, recipient: Option<&str>) -> Result<Vec<ScanEntry>> {
        let headers: Vec<Header> = self.post(
            SCAN,
            Scan {
                recipient: recipient.map(str::to_owned),
            },
        )?;
        Ok(headers
            .into_iter()
            .map(|header| ScanEntry::from_header(self, header))
            .collect())
    }

    fn read(&self, id: &str, peek: bool) -> Result<String> {
        self.post(
            READ,
            Read {
                id: id.to_owned(),
                peek,
            },
        )
    }

    fn discard(&self, id: &str) -> Result<()> {
        self.post(DISCARD, Discard { id: id.to_owned() })
    }

    fn status(&self, id: &str) -> Result<Option<(String, &'static str)>> {
        let receipt: Option<ReceiptState> = self.post(RECEIPT, Receipt { id: id.to_owned() })?;
        Ok(receipt.map(|value| (value.recipient, value.state.as_str())))
    }
}

fn check_response(
    mut response: ureq::http::Response<ureq::Body>,
    path: &str,
) -> Result<ureq::http::Response<ureq::Body>> {
    let status = response.status();
    if status == 200 {
        return Ok(response);
    }
    let failure: Failure = response
        .body_mut()
        .read_json()
        .with_context(|| format!("AgentMail HTTP {status} on {path}: invalid error response"))?;
    bail!(
        "AgentMail HTTP {status} ({:?}): {}",
        failure.kind,
        failure.message
    )
}

fn stream_events(
    mut reader: impl BufRead,
    mut emit: impl FnMut(WatchEvent) -> Result<()>,
) -> Result<()> {
    let mut line = String::new();
    let mut data = String::new();
    let mut event_name = String::new();
    let mut first_line = true;
    let mut initialized = false;
    while reader
        .read_line(&mut line)
        .context("reading AgentMail HTTP watch stream")?
        != 0
    {
        let field = line.trim_end_matches(['\r', '\n']);
        let field = if std::mem::take(&mut first_line) {
            field.trim_start_matches('\u{feff}')
        } else {
            field
        };
        if field.is_empty() {
            if !data.is_empty() && (event_name.is_empty() || event_name == "message") {
                let event: WatchEvent =
                    serde_json::from_str(&data).context("invalid AgentMail HTTP watch event")?;
                ensure!(
                    initialized || event.reset,
                    "AgentMail HTTP watch did not start with a reset"
                );
                emit(event)?;
                initialized = true;
            }
            event_name.clear();
            data.clear();
        } else if !field.starts_with(':') {
            let (name, value) = field.split_once(':').unwrap_or((field, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match name {
                "data" => {
                    data.push_str(value);
                    data.push('\n');
                }
                "event" => {
                    event_name.clear();
                    event_name.push_str(value);
                }
                _ => {}
            }
        }
        line.clear();
    }
    // SSE only dispatches complete events, never an unterminated final frame.
    Ok(())
}
