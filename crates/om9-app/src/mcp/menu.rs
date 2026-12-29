// SPDX-License-Identifier: LGPL-2.1-or-later
//! MCP menu catalog: which commands each menu has, what one needs, and the running command's
//! parameters, so a client can call a command without a mouse or the panels.
use super::Server;
use crate::{menu_catalog, session::{Controller, native_parameters::{NativeParameter, NativeValue}}};
use om9_addons::settings::{Kind, SettingSpec, SettingValue};
use serde_json::{Value, json};

/// Menus in the order the main menu shows them.
const MENUS: &[&str] = &[
    "File", "View", "Utilities", "Measure", "Curve", "Surface", "Solid", "Transform", "SubD", "Art",
    "Builder", "Tools", "Gems", "Setting", "Cutters", "Render",
];

/// `TransformArrayPolar` → `Transform Array Polar`, when nothing gives the command a name.
fn words(code: &str) -> String {
    let mut out = String::new();
    let mut lower = false;
    for ch in code.chars() {
        if ch.is_uppercase() && lower {
            out.push(' ');
        }
        lower = ch.is_lowercase() || ch.is_ascii_digit();
        out.push(ch);
    }
    out
}

fn value(v: &SettingValue) -> Value {
    match v {
        SettingValue::Bool(b) => json!(b),
        SettingValue::Int(i) => json!(i),
        SettingValue::Float(f) => json!(f),
        SettingValue::Str(s) => json!(s),
    }
}

/// One panel setting as a client needs it: how to type it, its value now and what it accepts.
fn setting(spec: &SettingSpec, now: &SettingValue, active: bool) -> Value {
    let mut row = json!({"option": spec.option, "label": spec.label, "value": value(now), "default": value(&spec.default)});
    let mut put = |key: &str, v: Value| {
        if !v.is_null() {
            row[key] = v;
        }
    };
    match &spec.kind {
        Kind::Bool => put("choices", json!(["Yes", "No"])),
        Kind::Int { min, max } => {
            put("min", json!(min));
            put("max", json!(max));
        }
        Kind::Float { min, max, unit, .. } => {
            put("min", json!(min));
            put("max", json!(max));
            let unit = unit.suffix().trim();
            if !unit.is_empty() {
                put("unit", json!(unit));
            }
        }
        Kind::Enum { choices } => put("choices", json!(choices)),
        Kind::Str { .. } | Kind::Path { .. } | Kind::Color => {}
    }
    if !active {
        put("active", json!(false));
    }
    row
}

/// One option of a built-in command.
fn native(have: &NativeParameter) -> Value {
    let mut row = json!({"option": have.option});
    match &have.value {
        NativeValue::Number(v) => row["value"] = json!((v * 1e6).round() / 1e6),
        NativeValue::Flag(v) => row["value"] = json!(v),
        NativeValue::Text(v) => row["value"] = json!(v),
        NativeValue::Action => row["type"] = json!("action"),
        NativeValue::Unknown => {}
    }
    if !have.choices.is_empty() {
        row["choices"] = json!(have.choices);
    }
    if !have.unit.is_empty() {
        row["unit"] = json!(have.unit);
    }
    row
}

/// The running command's parameters: the panel's settings, or its options with their values.
pub(super) fn parameters(controller: &Controller) -> Vec<Value> {
    if let Some(panel) = controller.addon_builder() {
        return panel
            .specs
            .iter()
            .filter(|spec| !panel.hidden(spec))
            .map(|spec| setting(spec, panel.values.get(&spec.key).unwrap_or(&spec.default), panel.active(spec)))
            .collect();
    }
    let Some(session) = controller.addon_session() else {
        return controller.native_parameters().iter().map(native).collect();
    };
    session
        .reply
        .options
        .iter()
        .map(|option| {
            let mut row = json!({"option": option.name});
            if let Some(v) = &option.value {
                row["value"] = json!(v);
            }
            match &option.kind {
                om9_addon_abi::session::OptionKind::Toggle => row["choices"] = json!(["Yes", "No"]),
                om9_addon_abi::session::OptionKind::Choice { choices } => row["choices"] = json!(choices),
                om9_addon_abi::session::OptionKind::Number => row["type"] = json!("number"),
                om9_addon_abi::session::OptionKind::Action => row["type"] = json!("action"),
            }
            row
        })
        .collect()
}

struct Row {
    code: String,
    menu: &'static str,
    label: String,
    enabled: bool,
}

/// The menu's name as the window shows it.
fn shown(menu: &'static str) -> &'static str {
    if menu == "SubD" { "TSClay" } else { menu }
}

fn rows(controller: &Controller) -> Vec<Row> {
    let features: Vec<crate::ui::Feature> =
        serde_json::from_str(include_str!("../../assets/features.json")).unwrap_or_default();
    let mut out = Vec::new();
    for menu in MENUS {
        let mut codes: Vec<String> = menu_catalog::category(menu).unwrap_or(&[]).iter().map(|c| (*c).to_owned()).collect();
        for extra in controller.extra_menu_commands(menu) {
            if !codes.contains(&extra) {
                codes.push(extra);
            }
        }
        for code in codes {
            if menu_catalog::DROPPED.contains(&code.as_str()) { continue; }
            if *menu == "SubD" && menu_catalog::TSCLAY_MENU_DROPPED.contains(&code.as_str()) { continue; }
            let target = controller.menu_icon_target(&code);
            let runs = target.as_ref().map_or(code.as_str(), |t| t.command.as_str());
            let window = menu_catalog::WINDOW.iter().find(|(name, _)| *name == code).map(|(_, label)| (*label).to_owned());
            let label = controller
                .addon_command_label(runs)
                .or(window)
                .or_else(|| features.iter().find(|f| f.id == runs).map(|f| f.name.clone()))
                .unwrap_or_else(|| words(&code));
            out.push(Row { enabled: target.is_some_and(|t| t.enabled), code, menu: shown(menu), label: label.replace("Clayoo", "TSClay") });
        }
    }
    out
}

impl Server {
    pub(super) fn menu(&self, args: &Value) -> Result<Value, String> {
        let controller = self.controller.as_ref().ok_or(super::NO_DOCUMENT)?;
        let text = |key: &str| args.get(key).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
        let rows = rows(controller);
        if let Some(feature) = text("feature") {
            let row = rows
                .iter()
                .find(|r| r.code.eq_ignore_ascii_case(feature))
                .or_else(|| rows.iter().find(|r| r.label.eq_ignore_ascii_case(feature)))
                .ok_or_else(|| format!("no menu command `{feature}`; list them with om9_menu"))?;
            let runs = controller.menu_icon_target(&row.code).map_or_else(|| row.code.clone(), |t| t.command);
            let mut out = json!({"feature": row.code, "label": row.label, "menu": row.menu, "enabled": row.enabled});
            if let Some((info, help)) = controller.addon_command_help(&runs) {
                if !info.command.aliases.is_empty() {
                    out["typed"] = json!(info.command.aliases);
                }
                let settings: Vec<Value> = info.settings.iter().map(|(spec, now)| setting(spec, now, true)).collect();
                if !settings.is_empty() {
                    out["settings"] = json!(settings);
                }
                if let Some(help) = help {
                    out["help"] = json!(help);
                }
            }
            return Ok(out);
        }
        let menu = text("menu").map(str::to_lowercase);
        let query = text("query").map(str::to_lowercase);
        if menu.is_none() && query.is_none() {
            let menus: Vec<Value> = MENUS
                .iter()
                .map(|m| json!({"menu": shown(m), "commands": rows.iter().filter(|r| r.menu == shown(m)).count()}))
                .collect();
            return Ok(json!({"menus": menus, "hint": "give `menu` to list one, `query` to search names, `feature` for one command's help and settings"}));
        }
        let found: Vec<Value> = rows
            .iter()
            .filter(|r| menu.as_ref().is_none_or(|m| r.menu.to_lowercase() == *m || (m == "subd" && r.menu == "TSClay")))
            .filter(|r| {
                query.as_ref().is_none_or(|q| {
                    let name = format!("{} {}", r.label, r.code).to_lowercase();
                    q.split_whitespace().all(|word| name.contains(word))
                })
            })
            .map(|r| json!({"feature": r.code, "label": r.label, "menu": r.menu, "enabled": r.enabled}))
            .collect();
        Ok(json!({"commands": found}))
    }
}
