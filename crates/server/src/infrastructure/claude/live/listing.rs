//! The host may return private paths, rules, account identifiers and hook
//! bodies. Build a new public value from a small allowlist.
use super::{Error, Result, Value};
use yiwocode_protocol::native::listing::Listing;

pub(super) fn project(method: &str, data: &Value) -> Result<Listing> {
    let list = |name: &str| data[name].as_array().ok_or(Error::Identity);
    let names = |key: &str| {
        list(key)?
            .iter()
            .map(|r| r["name"].as_str().map(str::to_owned).ok_or(Error::Identity))
            .collect::<Result<Vec<_>>>()
    };
    let boolean = |v: &Value| v.as_bool().ok_or(Error::Identity);
    let result = match method {
        "get_settings" => {
            use yiwocode_protocol::native::listing::SettingsGroup;
            let sources = list("sources")?;
            if sources.len() > 5 {
                return Err(Error::Identity);
            }
            let groups = std::iter::once(&data["effective"])
                .chain(sources.iter().map(|s| &s["settings"]))
                .map(|obj| {
                    let all = obj.as_object().ok_or(Error::Identity)?;
                    let mut fields = all
                        .keys()
                        .filter(|s| SettingsGroup::public(s))
                        .cloned()
                        .collect::<Vec<_>>();
                    fields.sort_unstable();
                    let hidden =
                        u32::try_from(all.len() - fields.len()).map_err(|_| Error::Identity)?;
                    Ok(SettingsGroup { fields, hidden })
                })
                .collect::<Result<_>>()?;
            Listing::Config {
                groups,
                layers: None,
            }
        }
        "commands" => {
            let entries = list("commands")?;
            let mut names = Vec::new();
            if entries.len() > 2048 {
                return Err(Error::Identity);
            }
            for row in entries {
                let name = row["name"].as_str().ok_or(Error::Identity)?;
                if row["builtin"] == true
                    && !name.starts_with('_')
                    && name != "workflow-launch-exec"
                {
                    names.push(name.to_owned());
                }
            }
            let hidden = (entries.len() - names.len()) as u32;
            names.sort_unstable();
            Listing::Commands { names, hidden }
        }
        "get_session_cost" => {
            let text = data["text"].as_str().ok_or(Error::Identity)?;
            let mut estimates = text
                .lines()
                .filter_map(|s| s.strip_prefix("Estimated cost:"));
            let usd = estimates
                .next()
                .and_then(|v| v.trim().strip_prefix('$'))
                .ok_or(Error::Identity)?;
            if estimates.next().is_some() {
                return Err(Error::Identity);
            }
            let amount =
                usd.strip_suffix(" (costs may be inaccurate due to usage of unknown models)");
            Listing::Cost {
                usd: amount.unwrap_or(usd).into(),
                uncertain: amount.is_some(),
            }
        }
        "get_binary_version" if data["version"] == super::process::VERSION => Listing::Version {
            version: super::process::VERSION.to_owned(),
        },
        "list_models" => Listing::Models {
            names: list("models")?
                .iter()
                .map(|m| {
                    let alias = m["value"].as_str().ok_or(Error::Identity)?;
                    let target = m["resolvedModel"].as_str().ok_or(Error::Identity)?;
                    if ![alias, target]
                        .into_iter()
                        .all(yiwocode_protocol::native::model_id)
                    {
                        return Err(Error::Identity);
                    }
                    let separator = if alias.contains(':') || target.contains(':') {
                        " → "
                    } else {
                        ":"
                    };
                    Ok(format!("{alias}{separator}{target}"))
                })
                .collect::<Result<Vec<_>>>()?,
        },
        "reload_output_styles" => Listing::Styles {
            names: list("available_output_styles")?
                .iter()
                .map(|s| s.as_str().map(str::to_owned).ok_or(Error::Identity))
                .collect::<Result<Vec<_>>>()?,
        },
        "get_usage" => {
            let session = &data["session"];
            let number = |key: &str| {
                session[key]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or(Error::Identity)
            };
            let cost = session["total_cost_usd"]
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .ok_or(Error::Identity)?;
            // Native estimates can contain binary floating point noise.
            // Never misrepresent a positive amount as zero.
            let decimal = format!("{cost:.12}");
            let usd = decimal.trim_end_matches('0').trim_end_matches('.');
            if cost > 0.0 && usd == "0" {
                return Err(Error::Identity);
            }
            Listing::Usage {
                usd: usd.to_owned(),
                api_ms: number("total_api_duration_ms")?,
                added: number("total_lines_added")?,
                removed: number("total_lines_removed")?,
                limits: boolean(&data["rate_limits_available"])?,
            }
        }
        "get_hooks_listing" => Listing::Hooks {
            events: names("eventCatalog")?,
            configured: u32::try_from(list("hooks")?.len()).map_err(|_| Error::Identity)?,
            disabled: boolean(&data["policy"]["allDisabled"])?,
        },
        "reload_plugins" => Listing::Plugins {
            manifests: None,
            names: names("plugins")?,
            held: boolean(&data["held"])?,
            errors: data["error_count"]
                .as_u64()
                .and_then(|n| n.try_into().ok())
                .ok_or(Error::Identity)?,
        },
        "reload_skills" => Listing::Skills {
            names: names("skills")?,
        },
        "list_permission_rules" => {
            let state = &data["state"];
            let (mut ask, mut deny, mut allow) = (0, 0, 0);
            for rule in state["rules"].as_array().ok_or(Error::Identity)? {
                match rule["behavior"].as_str() {
                    Some("allow") => allow += 1,
                    Some("ask") => ask += 1,
                    Some("deny") => deny += 1,
                    _ => return Err(Error::Identity),
                }
            }
            Listing::Permissions {
                ask,
                deny,
                allow,
                managed: boolean(&state["managedOnly"])?,
            }
        }
        _ => return Err(Error::Identity),
    };
    if !result.valid() {
        return Err(Error::Identity);
    }
    Ok(result)
}

#[test]
fn claude_extension_listing_never_returns_paths_or_rules() {
    use serde_json::json;
    for (method, data, expected) in [
        (
            "get_settings",
            json!({"effective":{"permissions":{"ask":["private"]},"private_field":true},"sources":[{"source":"flagSettings","settings":{"env":{"private":"private"}}}]}),
            json!({"kind":"config","groups":[{"fields":["permissions"],"hidden":1},{"fields":["env"],"hidden":0}]}),
        ),
        (
            "commands",
            json!({"commands":[{"name":"__internal","builtin":true},{"name":"workflow-launch-exec","builtin":true},{"name":"private"},{"name":"compact","builtin":true,"description":"private"}]}),
            json!({"kind":"commands","names":["compact"],"hidden":3}),
        ),
        (
            "get_session_cost",
            json!({"text":"Estimated cost: $0.0100\nprivate"}),
            json!({"kind":"cost","usd":"0.0100","uncertain":false}),
        ),
        (
            "get_session_cost",
            json!({"text":"Estimated cost: $0.0100 (costs may be inaccurate due to usage of unknown models)"}),
            json!({"kind":"cost","usd":"0.0100","uncertain":true}),
        ),
        (
            "get_binary_version",
            json!({"version":"2.1.353","path":"private"}),
            json!({"kind":"version","version":"2.1.353"}),
        ),
        (
            "get_usage",
            json!({"rate_limits_available":false,"rate_limits":"private","session":{"total_cost_usd":0.001,"total_api_duration_ms":99,"total_lines_added":1,"total_lines_removed":0,"model_usage":"private"}}),
            json!({"kind":"usage","limits":false,"usd":"0.001","apiMs":99,"added":1,"removed":0}),
        ),
        (
            "list_models",
            json!({"models":[{"value":"default","resolvedModel":"selected","description":"private"}]}),
            json!({"kind":"models","names":["default:selected"]}),
        ),
        (
            "list_models",
            json!({"models":[{"value":"custom/model:1","resolvedModel":"custom/model:1","description":"private"}]}),
            json!({"kind":"models","names":["custom/model:1 → custom/model:1"]}),
        ),
        (
            "reload_plugins",
            json!({"held":true,"error_count":0,"plugins":[{"name":"ok","path":"private","source":"private"}]}),
            json!({"kind":"plugins","names":["ok"],"held":true,"errors":0}),
        ),
        (
            "list_permission_rules",
            json!({"state":{"rules":[{"behavior":"deny","rule":"private"}],"managedOnly":true,"originalCwd":"private"}}),
            json!({"kind":"permissions","ask":0,"deny":1,"allow":0,"managed":true}),
        ),
        (
            "get_hooks_listing",
            json!({"policy":{"allDisabled":false},"eventCatalog":[{"name":"Stop","description":"private"}],"hooks":[{"command":"private"}]}),
            json!({"kind":"hooks","configured":1,"events":["Stop"],"disabled":false}),
        ),
    ] {
        assert_eq!(
            serde_json::to_value(project(method, &data).unwrap()).unwrap(),
            expected
        );
    }
    assert!(
        project(
            "reload_skills",
            &json!({"skills":[{"name":"private/path"}]})
        )
        .is_err()
    );
}

#[test]
fn claude_usage_shows_native_estimates_with_bounded_decimal_precision() {
    let mut data = serde_json::json!({"rate_limits_available":false,"session":{"total_cost_usd":0.025678400000000004,"total_api_duration_ms":958,"total_lines_added":0,"total_lines_removed":0}});
    assert!(matches!(project("get_usage",&data),Ok(Listing::Usage{usd,..}) if usd=="0.0256784"));
    for cost in [-0.1, 1e-20, 1e20] {
        data["session"]["total_cost_usd"] = serde_json::json!(cost);
        assert!(project("get_usage", &data).is_err());
    }
}
