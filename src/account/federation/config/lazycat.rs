use super::{Protocol, Provider};

const ID: &str = "lazycat";

pub(super) fn merge(providers: &mut Vec<Provider>, env: impl Fn(&str) -> Option<String>) {
    let issuer = env("LUNE_OIDC_ISSUER");
    let client_id = env("LUNE_OIDC_CLIENT_ID");
    let client_secret = env("LUNE_OIDC_CLIENT_SECRET");
    let auto_login = env("LUNE_OIDC_AUTO_LOGIN").as_deref() == Some("true");
    if issuer.is_none() && client_id.is_none() && client_secret.is_none() && !auto_login {
        return;
    }

    // A partially configured platform provider must not fall back to a saved issuer with its ID.
    providers.retain(|p| p.id != ID);
    let (Some(issuer), Some(client_id), Some(client_secret)) = (issuer, client_id, client_secret)
    else {
        return;
    };
    if client_secret.trim().is_empty() {
        return;
    }
    let provider = Provider {
        id: ID.into(),
        name: "LazyCat".into(),
        button_text: String::new(),
        enabled: true,
        protocol: Protocol::Oidc,
        issuer,
        client_id,
        client_secret,
        enable_registration: true,
        min_trust_level: 0,
        legacy: false,
        auto_login,
    };
    providers.extend(provider.validate());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn saved_providers() -> Vec<Provider> {
        [ID, "work"]
            .into_iter()
            .map(|id| {
                let config = json!({
                    "id": id, "enabled": true, "issuer": "https://stored.example",
                    "clientId": "existing-client", "autoLogin": true
                });
                Provider::parse(&config, false).unwrap()
            })
            .collect()
    }

    #[test]
    fn only_the_configured_platform_can_request_automatic_login() {
        let mut result = saved_providers();
        merge(&mut result, |_| None);
        assert_eq!(result.len(), 2);
        assert!(result.iter().all(|p| !p.auto_login));

        for (issuer, secret, flag, valid, auto) in [
            (
                "https://box.example/sys/oauth",
                Some("fixture"),
                "true",
                true,
                true,
            ),
            (
                "https://box.example/sys/oauth",
                Some("fixture"),
                "false",
                true,
                false,
            ),
            ("https://box.example/sys/oauth", None, "true", false, false),
            (
                "https://box.example/sys/oauth",
                Some(" "),
                "true",
                false,
                false,
            ),
            ("http://box.example", Some("fixture"), "true", false, false),
        ] {
            let mut result = saved_providers();
            merge(&mut result, |k| {
                match k {
                    "LUNE_OIDC_ISSUER" => Some(issuer),
                    "LUNE_OIDC_CLIENT_ID" => Some("deployed"),
                    "LUNE_OIDC_CLIENT_SECRET" => secret,
                    "LUNE_OIDC_AUTO_LOGIN" => Some(flag),
                    _ => unreachable!(),
                }
                .map(String::from)
            });
            assert!(result.iter().any(|p| p.id == "work"));
            let platform = result.iter().find(|p| p.id == ID);
            assert_eq!(platform.is_some(), valid);
            if let Some(platform) = platform {
                assert_eq!(platform.issuer, issuer);
                assert_eq!(platform.auto_login, auto);
                assert_eq!(platform.callback_path(), "/api/auth/oidc/callback/lazycat");
            }
        }
    }
}
