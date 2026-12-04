//! Who is in the neko room, the remote browser's downloads, and what neko's page tells the app has
//! happened there. Names, file names and chat text come from other people: they are tidied before
//! they reach a menu or a notification.

use serde::Deserialize;

pub const MAX_NAME: usize = 40;
pub const MAX_TEXT: usize = 200;
pub const MAX_PEOPLE: usize = 30;
pub const MAX_FILES: usize = 50;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Person {
    pub name: String,
    /// This is us.
    #[serde(default)]
    pub me: bool,
    /// Has control of the remote desktop.
    #[serde(default)]
    pub host: bool,
    #[serde(default)]
    pub watching: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct RemoteFile {
    /// As neko has it, so that it can be asked for.
    pub name: String,
    #[serde(default)]
    pub size: u64,
}

/// neko's file transfer, when the server has it on.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Files {
    #[serde(default)]
    pub download: bool,
    #[serde(default)]
    pub upload: bool,
    #[serde(default)]
    pub list: Vec<RemoteFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Chat,
    ControlTaken,
    ControlRequest,
    Joined,
    Left,
    RemoteFile,
}

/// Which setting lets an event through.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Setting {
    Chat,
    Control,
    People,
    /// No setting: it only happens while Save New Remote Downloads is off.
    Always,
}

#[derive(Debug, Deserialize)]
pub struct Event {
    pub kind: Kind,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub text: String,
}

impl Event {
    pub fn setting(&self) -> Setting {
        match self.kind {
            Kind::Chat => Setting::Chat,
            Kind::ControlTaken | Kind::ControlRequest => Setting::Control,
            Kind::Joined | Kind::Left => Setting::People,
            Kind::RemoteFile => Setting::Always,
        }
    }

    /// The notification's title and text.
    pub fn notification(&self) -> (String, String) {
        let who = Some(clean(&self.name, MAX_NAME))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Someone".into());
        match self.kind {
            Kind::Chat => (who, clean(&self.text, MAX_TEXT)),
            Kind::ControlTaken => (
                "Control taken".into(),
                format!("{who} has control of the remote desktop now"),
            ),
            Kind::ControlRequest => (
                "Control requested".into(),
                format!("{who} asks for control of the remote desktop"),
            ),
            Kind::Joined => (format!("{who} joined"), "They are in the room now".into()),
            Kind::Left => (format!("{who} left"), "They are no longer in the room".into()),
            Kind::RemoteFile => (
                "Remote download ready".into(),
                format!("{} — save it from Browser › Remote Downloads", clean(&self.name, MAX_TEXT)),
            ),
        }
    }
}

/// One line without control characters, at most `max` characters.
pub fn clean(text: &str, max: usize) -> String {
    let line = text
        .split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let cut: String = line.chars().take(max.saturating_sub(1)).collect();
    cut.trim_end().to_string() + "…"
}

/// Names tidied, at most `MAX_PEOPLE`.
pub fn tidy_people(people: Vec<Person>) -> Vec<Person> {
    people
        .into_iter()
        .take(MAX_PEOPLE)
        .map(|p| Person {
            name: clean(&p.name, MAX_NAME),
            ..p
        })
        .collect()
}

impl Files {
    /// At most `MAX_FILES`, none without a name.
    pub fn tidy(mut self) -> Self {
        self.list.retain(|f| !f.name.is_empty() && !f.name.contains(['/', '\0']));
        self.list.truncate(MAX_FILES);
        self
    }
}

/// "812 bytes", "2.3 MB": decimal units, as Finder shows them.
pub fn size_label(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64;
    for unit in ["KB", "MB", "GB", "TB"] {
        value /= 1000.0;
        if value < 999.95 || unit == "TB" {
            return if value < 10.0 {
                format!("{value:.1} {unit}")
            } else {
                format!("{value:.0} {unit}")
            };
        }
    }
    unreachable!()
}

/// How a person shows in the Room menu.
pub fn person_label(person: &Person) -> String {
    let mut label = person.name.clone();
    if label.is_empty() {
        label = "Someone".into();
    }
    if person.me {
        label += " (you)";
    }
    if person.host {
        label += " — has control";
    } else if !person.watching {
        label += " — not watching";
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_text_from_other_people() {
        assert_eq!(clean("  Alice\n\tBob\u{7}  ", 40), "Alice Bob");
        assert_eq!(clean("abcdefgh", 5), "abcd…");
        assert_eq!(clean("ab  cdef", 4), "ab…");
        assert_eq!(clean("", 5), "");
        assert_eq!(clean("ääääää", 3), "ää…");
    }

    #[test]
    fn notifications_read_well() {
        let ev = |kind, name: &str, text: &str| Event {
            kind,
            name: name.into(),
            text: text.into(),
        };
        assert_eq!(
            ev(Kind::Chat, "Alice", "hi\nthere").notification(),
            ("Alice".into(), "hi there".into())
        );
        assert_eq!(
            ev(Kind::ControlTaken, "", "").notification().1,
            "Someone has control of the remote desktop now"
        );
        assert_eq!(ev(Kind::Joined, "Bob", "").notification().0, "Bob joined");
        assert_eq!(ev(Kind::Chat, "", "").setting(), Setting::Chat);
        assert_eq!(ev(Kind::ControlRequest, "", "").setting(), Setting::Control);
        assert_eq!(ev(Kind::Left, "", "").setting(), Setting::People);
        assert_eq!(ev(Kind::RemoteFile, "", "").setting(), Setting::Always);
        let e: Event = serde_json::from_str(r#"{"kind":"control-request","name":"C"}"#).unwrap();
        assert_eq!((e.kind, e.text.as_str()), (Kind::ControlRequest, ""));
        assert!(serde_json::from_str::<Event>(r#"{"kind":"delete-everything"}"#).is_err());
    }

    #[test]
    fn sizes_read_like_finder() {
        assert_eq!(size_label(0), "0 bytes");
        assert_eq!(size_label(999), "999 bytes");
        assert_eq!(size_label(1000), "1.0 KB");
        assert_eq!(size_label(2_345_678), "2.3 MB");
        assert_eq!(size_label(45_600_000), "46 MB");
        assert_eq!(size_label(999_990), "1.0 MB");
        assert_eq!(size_label(7_000_000_000_000_000), "7000 TB");
    }

    #[test]
    fn people_and_files_are_tidied() {
        let many = (0..40)
            .map(|i| Person {
                name: format!("p{i}\n"),
                ..Default::default()
            })
            .collect();
        let people = tidy_people(many);
        assert_eq!((people.len(), people[0].name.as_str()), (MAX_PEOPLE, "p0"));

        let files = Files {
            list: ["a.pdf", "", "x/y", "b.zip"]
                .iter()
                .map(|n| RemoteFile {
                    name: n.to_string(),
                    size: 1,
                })
                .collect(),
            ..Default::default()
        }
        .tidy();
        let names: Vec<_> = files.list.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["a.pdf", "b.zip"]);
    }

    #[test]
    fn people_labels() {
        let p = |name: &str, me, host, watching| Person {
            name: name.into(),
            me,
            host,
            watching,
        };
        assert_eq!(person_label(&p("Ann", true, true, true)), "Ann (you) — has control");
        assert_eq!(person_label(&p("Bo", false, false, false)), "Bo — not watching");
        assert_eq!(person_label(&p("", false, false, true)), "Someone");
    }
}
