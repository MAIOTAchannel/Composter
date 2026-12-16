//! Java dialogs (`/dialog show`) as Bedrock forms.
//!
//! A dialog without inputs becomes a simple form (one button per action) or, for a confirmation,
//! a modal form. A dialog with inputs becomes a custom form (labels for the body, a text field, a
//! toggle, a dropdown or a slider per input) whose submit runs the dialog's first action, with
//! `$(key)` of a `dynamic/run_command` template replaced by the submitted values. Bedrock has no
//! URL, clipboard or command-suggestion actions: those are said in the chat instead.
//!
//! The field names are those of the 26.3 `net.minecraft.server.dialog` codecs.

use composter_nbt::{Compound, Tag};
use serde_json::{Value, json};

/// Form ids at and above this value belong to dialogs; the core hands out the small ones.
pub(crate) const FORM_ID_BASE: u32 = 0x4000_0000;

/// What a button or submit does.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Action {
    None,
    /// `run_command`.
    Command(String),
    /// `dynamic/run_command`: the template with `$(key)` macros.
    Template(String),
    /// `show_dialog`: another dialog, by id or inline.
    Show(Tag),
    /// An action Bedrock cannot perform (URL, clipboard, suggestion): shown as a chat line.
    Say(String),
}

#[derive(Debug, Clone, PartialEq)]
enum InputKind {
    Text,
    Bool { on_true: String, on_false: String },
    Options(Vec<String>),
    Range { start: f64, step: f64 },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Input {
    key: String,
    /// The position of the input among the form elements (its answer's index).
    element: usize,
    kind: InputKind,
}

/// How the answer of a form is read.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Pending {
    /// A simple form: the answer is the index of the button.
    Buttons(Vec<Action>),
    /// A modal form: the answer is `true` for the first button.
    Modal(Action, Action),
    /// A custom form: the answer is the list of the element values.
    Inputs { inputs: Vec<Input>, submit: Action },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Built {
    pub json: String,
    pub pending: Pending,
    /// `after_action: none`: the dialog stays open, so an answer shows the form again.
    pub reshow: bool,
}

/// What an answer asks the frontend to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Outcome {
    /// Run a command as the player (with the leading slash).
    Run(String),
    /// Show another dialog.
    Open(Tag),
    /// Tell the player.
    Say(String),
}

/// The dialogs the vanilla data pack registers, in the order of the registry (the network ids of
/// `ViewUpdate::ShowDialog`).
const REGISTERED: [&str; 3] = [
    "minecraft:custom_options",
    "minecraft:quick_actions",
    "minecraft:server_links",
];

/// The registered dialog of a registry index, or by identifier, as an inline definition. The three
/// vanilla ones carry no entries (their tags are empty) and only a back button.
pub(crate) fn registered(index: usize) -> Option<Tag> {
    registered_named(REGISTERED.get(index)?)
}

fn registered_named(id: &str) -> Option<Tag> {
    let (title, kind) = match id.strip_prefix("minecraft:")? {
        "custom_options" => ("Custom Options", "dialog_list"),
        "quick_actions" => ("Quick Actions", "dialog_list"),
        "server_links" => ("Server Links", "server_links"),
        _ => return None,
    };
    let mut dialog = Compound::default();
    dialog.insert("type", Tag::String(format!("minecraft:{kind}")));
    dialog.insert("title", Tag::String(title.to_owned()));
    dialog.insert("dialogs", Tag::List(Vec::new()));
    let mut exit = Compound::default();
    exit.insert("label", Tag::String("Back".to_owned()));
    dialog.insert("exit_action", Tag::Compound(exit));
    Some(Tag::Compound(dialog))
}

/// A dialog given by identifier or inline.
pub(crate) fn resolve(reference: &Tag) -> Option<Tag> {
    match reference {
        Tag::String(id) => registered_named(id),
        Tag::Compound(_) => Some(reference.clone()),
        _ => None,
    }
}

fn translated(key: &str) -> Option<&'static str> {
    Some(match key {
        "gui.back" => "Back",
        "gui.ok" => "OK",
        "gui.yes" => "Yes",
        "gui.no" => "No",
        "gui.cancel" => "Cancel",
        "gui.proceed" => "Proceed",
        "gui.done" => "Done",
        "gui.acknowledge" => "Acknowledge",
        "gui.toTitle" => "Back to Title Screen",
        "menu.custom_options" | "menu.custom_options.title" => "Custom Options",
        "menu.quick_actions" | "menu.quick_actions.title" => "Quick Actions",
        "menu.server_links" | "menu.server_links.title" => "Server Links",
        _ => return None,
    })
}

/// The plain text of a text component (a string, a compound with `text` or `translate` and `extra`,
/// or a list of them).
pub(crate) fn text(tag: &Tag) -> String {
    match tag {
        Tag::String(s) => s.clone(),
        Tag::List(parts) => parts.iter().map(text).collect(),
        Tag::Compound(c) => {
            let mut out = String::new();
            if let Some(s) = c.get_str("text") {
                out.push_str(s);
            } else if let Some(key) = c.get_str("translate") {
                out.push_str(
                    &c.get_str("fallback")
                        .map(str::to_owned)
                        .or_else(|| translated(key).map(str::to_owned))
                        .unwrap_or_else(|| key.to_owned()),
                );
            }
            if let Some(Tag::List(extra)) = c.get("extra") {
                out.extend(extra.iter().map(text));
            }
            out
        }
        Tag::Byte(v) => v.to_string(),
        Tag::Int(v) => v.to_string(),
        _ => String::new(),
    }
}

fn kind_of(dialog: &Compound) -> &str {
    let kind = dialog.get_str("type").unwrap_or("");
    kind.strip_prefix("minecraft:").unwrap_or(kind)
}

fn number(tag: &Tag) -> Option<f64> {
    Some(match tag {
        Tag::Byte(v) => f64::from(*v),
        Tag::Short(v) => f64::from(*v),
        Tag::Int(v) => f64::from(*v),
        Tag::Long(v) => *v as f64,
        Tag::Float(v) => f64::from(*v),
        Tag::Double(v) => *v,
        _ => return None,
    })
}

fn flag(tag: Option<&Tag>, default: bool) -> bool {
    match tag {
        Some(Tag::Byte(v)) => *v != 0,
        _ => default,
    }
}

fn action_of(tag: Option<&Tag>) -> Action {
    let Some(Tag::Compound(c)) = tag else {
        return Action::None;
    };
    let kind = c.get_str("type").unwrap_or("");
    let kind = kind.strip_prefix("minecraft:").unwrap_or(kind);
    let string = |key: &str| c.get_str(key).unwrap_or("").to_owned();
    match kind {
        "run_command" => Action::Command(string("command")),
        "dynamic/run_command" => Action::Template(string("template")),
        "show_dialog" => c.get("dialog").cloned().map_or(Action::None, Action::Show),
        "open_url" => Action::Say(format!("Open this link: {}", string("url"))),
        "copy_to_clipboard" => Action::Say(string("value")),
        "suggest_command" => Action::Say(format!("Suggested command: {}", string("command"))),
        // `change_page` turns the page of a written book and `custom` raises a custom click event
        // (an id and a payload) for plugins: neither has a consumer on this server, and Bedrock
        // forms have neither, so a button with one of them only closes the form.
        "change_page" | "custom" => Action::None,
        _ => Action::None,
    }
}

/// A button: its label and what it does.
fn button(tag: &Tag, default_label: &str) -> (String, Action) {
    match tag {
        Tag::Compound(c) => (
            c.get("label")
                .map_or_else(|| default_label.to_owned(), text),
            action_of(c.get("action")),
        ),
        _ => (default_label.to_owned(), Action::None),
    }
}

/// An item stack body as one line: `3x Diamond Sword`, or its custom name when it has one.
fn item_line(item: &Compound) -> String {
    let count = item.get("count").and_then(number).unwrap_or(1.0) as i64;
    let custom = match item.get("components") {
        Some(Tag::Compound(components)) => components
            .get("minecraft:custom_name")
            .or_else(|| components.get("custom_name"))
            .map(text),
        _ => None,
    };
    let name = custom.filter(|n| !n.is_empty()).unwrap_or_else(|| {
        let id = item.get_str("id").unwrap_or("air");
        let path = id.strip_prefix("minecraft:").unwrap_or(id);
        path.split('_')
            .map(|word| {
                let mut chars = word.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().chain(chars).collect::<String>())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" ")
    });
    if count == 1 { name } else { format!("{count}x {name}") }
}

fn body_lines(common: &Compound) -> Vec<String> {
    let mut lines = Vec::new();
    let mut one = |tag: &Tag| {
        if let Tag::Compound(c) = tag {
            let kind = c.get_str("type").unwrap_or("");
            if kind.strip_prefix("minecraft:").unwrap_or(kind) == "item" {
                // A form cannot draw an item: its description, then the stack in words.
                if let Some(Tag::Compound(d)) = c.get("description") {
                    lines.push(d.get("contents").map(text).unwrap_or_default());
                } else if let Some(d) = c.get("description") {
                    lines.push(text(d));
                }
                if let Some(Tag::Compound(item)) = c.get("item") {
                    lines.push(item_line(item));
                }
            } else if let Some(contents) = c.get("contents") {
                lines.push(text(contents));
            } else if let Some(description) = c.get("description") {
                lines.push(match description {
                    Tag::Compound(d) => d.get("contents").map(text).unwrap_or_default(),
                    other => text(other),
                });
            }
        }
    };
    match common.get("body") {
        Some(Tag::List(list)) => list.iter().for_each(&mut one),
        Some(single @ Tag::Compound(_)) => one(single),
        _ => {}
    }
    lines.retain(|l| !l.is_empty());
    lines
}

fn title_of(dialog: &Compound) -> String {
    dialog.get("title").map(text).unwrap_or_default()
}

/// Builds the form for a dialog definition; `None` for a type this server has no form for.
///
/// `after_action` is `close` (the default), `none` or `wait_for_response`. With `none` the dialog
/// stays on screen after a button, so the form is shown again once the action ran. Bedrock has no
/// waiting screen: `wait_for_response` closes like `close`, and whatever the command shows (a
/// dialog, a message) is what replaces the dialog.
pub(crate) fn build(dialog: &Tag) -> Option<Built> {
    let Tag::Compound(d) = dialog else {
        return None;
    };
    let after = d.get_str("after_action").unwrap_or("close");
    let reshow = after.strip_prefix("minecraft:").unwrap_or(after) == "none";
    let mut built = form(d)?;
    built.reshow = reshow;
    Some(built)
}

fn form(d: &Compound) -> Option<Built> {
    let title = title_of(d);
    let content = body_lines(d).join("\n");
    let has_inputs = matches!(d.get("inputs"), Some(Tag::List(l)) if !l.is_empty());

    // The buttons of the dialog (label, action) in order, and the one a submit runs.
    let kind = kind_of(d);
    let mut buttons: Vec<(String, Action)> = Vec::new();
    let mut modal = None;
    match kind {
        "notice" => buttons.push(match d.get("action") {
            Some(t) => button(t, "OK"),
            None => ("OK".to_owned(), Action::None),
        }),
        "confirmation" => {
            let yes = d.get("yes").map_or_else(|| ("Yes".into(), Action::None), |t| button(t, "Yes"));
            let no = d.get("no").map_or_else(|| ("No".into(), Action::None), |t| button(t, "No"));
            modal = Some((yes.clone(), no.clone()));
            buttons.push(yes);
            buttons.push(no);
        }
        "multi_action" => {
            if let Some(Tag::List(actions)) = d.get("actions") {
                buttons.extend(actions.iter().map(|a| button(a, "")));
            }
            if let Some(exit) = d.get("exit_action") {
                buttons.push(button(exit, "Back"));
            }
        }
        "dialog_list" => {
            let list: Vec<Tag> = match d.get("dialogs") {
                Some(Tag::List(list)) => list.clone(),
                Some(single @ (Tag::String(_) | Tag::Compound(_))) => vec![single.clone()],
                _ => Vec::new(),
            };
            for entry in list {
                let Some(Tag::Compound(sub)) = resolve(&entry) else {
                    continue;
                };
                let label = sub
                    .get("external_title")
                    .or_else(|| sub.get("title"))
                    .map(text)
                    .unwrap_or_default();
                buttons.push((label, Action::Show(entry)));
            }
            if let Some(exit) = d.get("exit_action") {
                buttons.push(button(exit, "Back"));
            }
        }
        "server_links" => {
            if let Some(exit) = d.get("exit_action") {
                buttons.push(button(exit, "Back"));
            }
        }
        _ => return None,
    }

    if has_inputs {
        return Some(custom_form(d, &title, buttons.first().map(|b| b.1.clone())));
    }
    if let Some((yes, no)) = modal {
        return Some(Built {
            json: json!({
                "type": "modal", "title": title, "content": content,
                "button1": yes.0, "button2": no.0,
            })
            .to_string(),
            pending: Pending::Modal(yes.1, no.1),
            reshow: false,
        });
    }
    let json = json!({
        "type": "form", "title": title, "content": content,
        "buttons": buttons.iter().map(|(label, _)| json!({ "text": label })).collect::<Vec<_>>(),
    });
    Some(Built {
        json: json.to_string(),
        pending: Pending::Buttons(buttons.into_iter().map(|b| b.1).collect()),
        reshow: false,
    })
}

fn custom_form(d: &Compound, title: &str, submit: Option<Action>) -> Built {
    let mut elements: Vec<Value> = Vec::new();
    for line in body_lines(d) {
        elements.push(json!({ "type": "label", "text": line }));
    }
    let mut inputs = Vec::new();
    if let Some(Tag::List(list)) = d.get("inputs") {
        for input in list {
            let Tag::Compound(c) = input else { continue };
            let key = c.get_str("key").unwrap_or("").to_owned();
            let label = c.get("label").map(text).unwrap_or_default();
            let kind = c.get_str("type").unwrap_or("");
            let kind = kind.strip_prefix("minecraft:").unwrap_or(kind);
            let element = elements.len();
            let (value, parsed) = match kind {
                "text" => (
                    json!({
                        "type": "input", "text": label, "placeholder": "",
                        "default": c.get_str("initial").unwrap_or(""),
                    }),
                    InputKind::Text,
                ),
                "boolean" => (
                    json!({ "type": "toggle", "text": label, "default": flag(c.get("initial"), false) }),
                    InputKind::Bool {
                        on_true: c.get_str("on_true").unwrap_or("true").to_owned(),
                        on_false: c.get_str("on_false").unwrap_or("false").to_owned(),
                    },
                ),
                "single_option" => {
                    let mut ids = Vec::new();
                    let mut names = Vec::new();
                    let mut default = 0;
                    if let Some(Tag::List(options)) = c.get("options") {
                        for (i, option) in options.iter().enumerate() {
                            let Tag::Compound(o) = option else { continue };
                            let id = o.get_str("id").unwrap_or("").to_owned();
                            names.push(o.get("display").map_or_else(|| id.clone(), text));
                            if flag(o.get("initial"), false) {
                                default = i;
                            }
                            ids.push(id);
                        }
                    }
                    (
                        json!({ "type": "dropdown", "text": label, "options": names, "default": default }),
                        InputKind::Options(ids),
                    )
                }
                "number_range" => {
                    let start = c.get("start").and_then(number).unwrap_or(0.0);
                    let end = c.get("end").and_then(number).unwrap_or(start + 1.0);
                    let step = c.get("step").and_then(number).unwrap_or(1.0).max(f64::EPSILON);
                    let initial = c.get("initial").and_then(number).unwrap_or(start);
                    (
                        json!({
                            "type": "slider", "text": label, "min": start, "max": end,
                            "step": step, "default": initial,
                        }),
                        InputKind::Range { start, step },
                    )
                }
                _ => continue,
            };
            elements.push(value);
            inputs.push(Input { key, element, kind: parsed });
        }
    }
    Built {
        json: json!({ "type": "custom_form", "title": title, "content": elements }).to_string(),
        pending: Pending::Inputs {
            inputs,
            submit: submit.unwrap_or(Action::None),
        },
        reshow: false,
    }
}

/// The value of an input as `$(key)` stands for it.
fn input_value(input: &Input, answer: &Value) -> String {
    match &input.kind {
        InputKind::Text => answer.as_str().unwrap_or("").to_owned(),
        InputKind::Bool { on_true, on_false } => {
            if answer.as_bool().unwrap_or(false) { on_true.clone() } else { on_false.clone() }
        }
        InputKind::Options(ids) => answer
            .as_u64()
            .and_then(|i| ids.get(i as usize))
            .cloned()
            .unwrap_or_default(),
        InputKind::Range { start, step } => {
            let raw = answer.as_f64().unwrap_or(*start);
            // A slider answers a multiple of the step above the start.
            let value = start + ((raw - start) / step).round() * step;
            if value.fract() == 0.0 { format!("{}", value as i64) } else { format!("{value}") }
        }
    }
}

fn substitute(template: &str, values: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("$(") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find(')') {
            Some(end) => {
                let key = &after[..end];
                if let Some((_, value)) = values.iter().find(|(k, _)| k == key) {
                    out.push_str(value);
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn perform(action: &Action, values: &[(String, String)]) -> Option<Outcome> {
    match action {
        Action::None => None,
        Action::Command(command) => Some(Outcome::Run(slash(command))),
        Action::Template(template) => Some(Outcome::Run(slash(&substitute(template, values)))),
        Action::Show(dialog) => Some(Outcome::Open(dialog.clone())),
        Action::Say(line) => Some(Outcome::Say(line.clone())),
    }
}

fn slash(command: &str) -> String {
    if command.starts_with('/') { command.to_owned() } else { format!("/{command}") }
}

/// What the answer of the player to a form asks for. `response` is the answer text; `None` when
/// the player closed the form (nothing happens).
pub(crate) fn respond(pending: &Pending, response: Option<&str>) -> Option<Outcome> {
    let answer: Value = serde_json::from_str(response?.trim()).ok()?;
    match pending {
        Pending::Buttons(actions) => {
            let index = answer.as_u64()? as usize;
            perform(actions.get(index)?, &[])
        }
        Pending::Modal(yes, no) => perform(if answer.as_bool()? { yes } else { no }, &[]),
        Pending::Inputs { inputs, submit } => {
            let list = answer.as_array()?;
            let values: Vec<(String, String)> = inputs
                .iter()
                .map(|input| {
                    let value = list.get(input.element).unwrap_or(&Value::Null);
                    (input.key.clone(), input_value(input, value))
                })
                .collect();
            perform(submit, &values)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(value: &Value) -> Tag {
        match value {
            Value::String(s) => Tag::String(s.clone()),
            Value::Bool(b) => Tag::Byte(i8::from(*b)),
            Value::Number(n) if n.is_i64() => Tag::Int(n.as_i64().unwrap() as i32),
            Value::Number(n) => Tag::Float(n.as_f64().unwrap() as f32),
            Value::Array(list) => Tag::List(list.iter().map(tag).collect()),
            Value::Object(map) => {
                let mut c = Compound::default();
                for (k, v) in map {
                    c.insert(k.clone(), tag(v));
                }
                Tag::Compound(c)
            }
            Value::Null => Tag::Byte(0),
        }
    }

    fn dialog(value: Value) -> Tag {
        tag(&value)
    }

    #[test]
    fn a_multi_action_dialog_is_a_simple_form_and_a_button_runs_its_command() {
        let built = build(&dialog(json!({
            "type": "minecraft:multi_action", "title": "Pick",
            "body": {"type": "minecraft:plain_message", "contents": "Hello"},
            "actions": [
                {"label": "Day", "action": {"type": "minecraft:run_command", "command": "time set day"}},
                {"label": "Night", "action": {"type": "minecraft:run_command", "command": "/time set night"}}],
            "exit_action": {"label": {"translate": "gui.back"}}
        })))
        .unwrap();
        let form: Value = serde_json::from_str(&built.json).unwrap();
        assert_eq!(form["type"], "form");
        assert_eq!(form["title"], "Pick");
        assert_eq!(form["content"], "Hello");
        assert_eq!(form["buttons"][2]["text"], "Back");
        assert_eq!(
            respond(&built.pending, Some("1\n")),
            Some(Outcome::Run("/time set night".into()))
        );
        assert_eq!(respond(&built.pending, Some("0")), Some(Outcome::Run("/time set day".into())));
        // The exit button, a closed form and an answer out of range do nothing.
        assert_eq!(respond(&built.pending, Some("2")), None);
        assert_eq!(respond(&built.pending, None), None);
        assert_eq!(respond(&built.pending, Some("9")), None);
    }

    #[test]
    fn after_action_none_shows_the_form_again_and_the_others_close_it() {
        let make = |after: Option<&str>| {
            let mut value = json!({
                "type": "minecraft:notice", "title": "T",
                "action": {"label": "Go", "action": {"type": "minecraft:run_command", "command": "say hi"}}
            });
            if let Some(after) = after {
                value["after_action"] = json!(after);
            }
            build(&dialog(value)).unwrap()
        };
        assert!(make(Some("none")).reshow);
        assert!(make(Some("minecraft:none")).reshow);
        assert!(!make(None).reshow);
        assert!(!make(Some("close")).reshow);
        assert!(!make(Some("wait_for_response")).reshow);
    }

    #[test]
    fn item_bodies_and_book_or_custom_actions() {
        let built = build(&dialog(json!({
            "type": "minecraft:multi_action", "title": "Shop",
            "body": [
                {"type": "minecraft:item", "item": {"id": "minecraft:diamond_sword", "count": 3},
                 "description": {"contents": "A fine blade"}},
                {"type": "minecraft:item",
                 "item": {"id": "minecraft:stick", "components": {"minecraft:custom_name": "Wand"}}}],
            "actions": [
                {"label": "Page", "action": {"type": "minecraft:change_page", "page": 2}},
                {"label": "Custom", "action": {"type": "minecraft:custom", "id": "x:y"}}]
        })))
        .unwrap();
        let form: Value = serde_json::from_str(&built.json).unwrap();
        assert_eq!(form["content"], "A fine blade\n3x Diamond Sword\nWand");
        // Neither action has a consumer: the buttons only close the form.
        assert_eq!(respond(&built.pending, Some("0")), None);
        assert_eq!(respond(&built.pending, Some("1")), None);
    }

    #[test]
    fn a_confirmation_is_a_modal_form() {
        let built = build(&dialog(json!({
            "type": "minecraft:confirmation", "title": "Sure?",
            "yes": {"label": "Yes", "action": {"type": "minecraft:run_command", "command": "say yes"}},
            "no": {"label": "No"}
        })))
        .unwrap();
        let form: Value = serde_json::from_str(&built.json).unwrap();
        assert_eq!((form["type"].as_str(), form["button1"].as_str()), (Some("modal"), Some("Yes")));
        assert_eq!(respond(&built.pending, Some("true\n")), Some(Outcome::Run("/say yes".into())));
        assert_eq!(respond(&built.pending, Some("false")), None);
    }

    #[test]
    fn inputs_become_a_custom_form_and_fill_the_template() {
        let built = build(&dialog(json!({
            "type": "minecraft:notice", "title": "Gift",
            "body": [{"type": "minecraft:plain_message", "contents": "Choose"}],
            "inputs": [
                {"type": "minecraft:text", "key": "who", "label": "Who", "initial": "me"},
                {"type": "minecraft:boolean", "key": "loud", "label": "Loud", "on_true": "loud", "on_false": "quiet"},
                {"type": "minecraft:single_option", "key": "item", "label": "Item",
                 "options": [{"id": "apple"}, {"id": "stick", "display": "Stick", "initial": true}]},
                {"type": "minecraft:number_range", "key": "n", "label": "Count",
                 "start": 1.5, "end": 10.5, "step": 1.0, "initial": 3.5}],
            "action": {"label": "Go", "action": {"type": "minecraft:dynamic/run_command",
                       "template": "give $(who) $(item) $(n) # $(loud) $(missing)"}}
        })))
        .unwrap();
        let form: Value = serde_json::from_str(&built.json).unwrap();
        assert_eq!(form["type"], "custom_form");
        let elements = form["content"].as_array().unwrap();
        let kinds: Vec<_> = elements.iter().map(|e| e["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["label", "input", "toggle", "dropdown", "slider"]);
        assert_eq!(elements[3]["default"], 1);
        assert_eq!(elements[4]["default"], 3.5);
        // The answer lists a value per element, `null` for the label.
        assert_eq!(
            respond(&built.pending, Some(r#"[null,"Bob",true,0,7.5]"#)),
            Some(Outcome::Run("/give Bob apple 7.5 # loud ".into()))
        );
        assert_eq!(respond(&built.pending, None), None);
    }

    #[test]
    fn dialog_lists_open_their_entries_and_registered_dialogs_resolve() {
        let built = build(&dialog(json!({
            "type": "minecraft:dialog_list", "title": "Menu",
            "dialogs": ["minecraft:server_links", {"type": "minecraft:notice", "title": "Inline"}]
        })))
        .unwrap();
        let form: Value = serde_json::from_str(&built.json).unwrap();
        assert_eq!(form["buttons"][0]["text"], "Server Links");
        assert_eq!(form["buttons"][1]["text"], "Inline");
        match respond(&built.pending, Some("0")) {
            Some(Outcome::Open(reference)) => {
                assert!(build(&resolve(&reference).unwrap()).is_some());
            }
            other => panic!("{other:?}"),
        }
        for index in 0..3 {
            assert!(build(&registered(index).unwrap()).is_some(), "{index}");
        }
        assert!(registered(3).is_none());
        assert!(build(&dialog(json!({"type": "minecraft:unknown"}))).is_none());
    }

    #[test]
    fn links_and_suggestions_are_said_in_the_chat() {
        let built = build(&dialog(json!({
            "type": "minecraft:multi_action", "title": "T",
            "actions": [{"label": "Site", "action": {"type": "minecraft:open_url", "url": "https://example.org"}}]
        })))
        .unwrap();
        assert_eq!(
            respond(&built.pending, Some("0")),
            Some(Outcome::Say("Open this link: https://example.org".into()))
        );
    }
}
