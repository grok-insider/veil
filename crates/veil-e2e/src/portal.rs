//! A desktop that can ask for the name of a file, and whoever answers it: a message bus with
//! nothing on it but the dialog of `xdg-desktop-portal`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};

use zbus::blocking::{Connection, connection};
use zbus::fdo;
use zbus::message::Header;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::rig::PATIENCE;
use crate::session::{Home, Leashed};
use crate::veil::{Cli, wait_until};

const PLACE: &str = "/org/freedesktop/portal/desktop";

/// The name of a format, and which files are of it.
type Kind = (String, Vec<(u32, String)>);

pub struct Portal {
    address: String,
    asked: Receiver<Asked>,
    connection: Connection,
    _bus: Leashed,
}

/// A dialog that is open, and what is in it. One to open a file has neither a name nor a folder.
pub struct Asked {
    pub name: String,
    pub folder: PathBuf,
    kinds: Vec<Kind>,
    who: String,
    place: OwnedObjectPath,
}

struct FileChooser(Sender<Asked>);

/// What whoever asked can close it with.
struct Dialog;

#[zbus::interface(name = "org.freedesktop.portal.Request")]
impl Dialog {
    fn close(&self) {}
}

#[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
impl FileChooser {
    async fn save_file(
        &self,
        _parent: String,
        _title: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(object_server)] objects: &zbus::ObjectServer,
    ) -> fdo::Result<OwnedObjectPath> {
        self.ask(options, header, objects).await
    }

    async fn open_file(
        &self,
        _parent: String,
        _title: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(object_server)] objects: &zbus::ObjectServer,
    ) -> fdo::Result<OwnedObjectPath> {
        self.ask(options, header, objects).await
    }
}

impl FileChooser {
    async fn ask(
        &self,
        mut options: HashMap<String, OwnedValue>,
        header: Header<'_>,
        objects: &zbus::ObjectServer,
    ) -> fdo::Result<OwnedObjectPath> {
        let odd = |what: &str| fdo::Error::InvalidArgs(what.into());
        let mut take = |name: &str| options.remove(name);
        let token = take("handle_token").and_then(|token| String::try_from(token).ok());
        let token = token.ok_or_else(|| odd("handle_token"))?;
        let kinds = take("filters").and_then(|kinds| Vec::<Kind>::try_from(kinds).ok());
        let kinds = kinds.ok_or_else(|| odd("filters"))?;
        // Only when a file is to be saved.
        let name = take("current_name").and_then(|name| String::try_from(name).ok());
        let folder = take("current_folder").and_then(|folder| Vec::<u8>::try_from(folder).ok());
        let folder = folder.and_then(|folder| String::from_utf8(folder).ok());
        let who = header.sender().ok_or_else(|| odd("sender"))?.to_string();
        let whose = who.trim_start_matches(':').replace('.', "_");
        let place = OwnedObjectPath::try_from(format!("{PLACE}/request/{whose}/{token}"))
            .map_err(|_| odd("handle_token"))?;
        objects.at(&place, Dialog).await?;
        let _ = self.0.send(Asked {
            name: name.unwrap_or_default(),
            folder: folder.unwrap_or_default().trim_end_matches('\0').into(),
            kinds,
            who,
            place: place.clone(),
        });
        Ok(place)
    }
}

impl Portal {
    /// Begin such a desktop, which is there until this is dropped.
    pub fn open(home: &Home) -> Self {
        let socket = home.join("bus");
        let rules = home.join("bus.conf");
        // The usual ones would start the services of the machine.
        let text = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
            socket.display()
        );
        fs::write(&rules, text).expect("rules for the bus");
        let mut bus = Command::new("dbus-daemon");
        bus.arg("--nofork")
            .arg(format!("--config-file={}", rules.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(fs::File::create(home.join("bus.log")).expect("log"));
        let bus = Leashed::start(&mut bus).expect("dbus-daemon runs");
        assert!(
            wait_until(PATIENCE, || socket.exists()),
            "there is no bus: {}",
            fs::read_to_string(home.join("bus.log")).unwrap_or_default()
        );
        let address = format!("unix:path={}", socket.display());
        let (tell, asked) = mpsc::channel();
        let connection = connection::Builder::address(address.as_str())
            .and_then(|bus| bus.serve_at(PLACE, FileChooser(tell)))
            .and_then(|bus| bus.name("org.freedesktop.portal.Desktop"))
            .and_then(connection::Builder::build)
            .expect("a place on the bus");
        Self {
            address,
            asked,
            connection,
            _bus: bus,
        }
    }

    /// The command as it is run on that desktop.
    pub fn on_it(&self, cli: Cli) -> Cli {
        cli.with("DBUS_SESSION_BUS_ADDRESS", &self.address)
    }

    /// The dialog that is opened next.
    pub fn asked(&self) -> Result<Asked, String> {
        let asked = self.asked.recv_timeout(PATIENCE);
        asked.map_err(|_| "no dialog was opened".into())
    }

    /// Open `path` or save as it, with the format of that name chosen.
    pub fn choose(&self, asked: &Asked, path: &Path, format: &str) {
        let kind = asked.kinds.iter().find(|(name, _)| name == format);
        let kind = kind.unwrap_or_else(|| panic!("there is no {format} in the dialog"));
        let uris = vec![as_uri(path)];
        let answer = HashMap::from([
            ("uris", Value::from(uris)),
            ("current_filter", Value::from(kind.clone())),
        ]);
        self.answer(asked, 0, &answer);
    }

    pub fn cancel(&self, asked: &Asked) {
        self.answer(asked, 1, &HashMap::new());
    }

    fn answer(&self, asked: &Asked, how: u32, answer: &HashMap<&str, Value<'_>>) {
        let (who, place) = (Some(asked.who.as_str()), &asked.place);
        self.connection
            .emit_signal(
                who,
                place,
                "org.freedesktop.portal.Request",
                "Response",
                &(how, answer),
            )
            .expect("an answer gets on the bus");
    }
}

impl Asked {
    /// The formats that can be chosen, the usual one first.
    pub fn formats(&self) -> Vec<&str> {
        self.kinds.iter().map(|(name, _)| name.as_str()).collect()
    }
}

fn as_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for byte in path.to_str().expect("a path that is text").bytes() {
        if byte.is_ascii_alphanumeric() || b"/._-".contains(&byte) {
            uri.push(byte.into());
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}
