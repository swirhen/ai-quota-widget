pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod gemini_web;

use crate::models::{EnabledProviders, ProviderSnapshot};
use reqwest::Client;

pub async fn fetch_all(
    client: &Client,
    enabled: &EnabledProviders,
    gemini_snap: ProviderSnapshot,
) -> Vec<ProviderSnapshot> {
    let claude_fut = async {
        if enabled.claude {
            Some(claude::fetch(client).await)
        } else {
            None
        }
    };
    let agy_fut = async {
        if enabled.antigravity {
            Some(antigravity::fetch(client).await)
        } else {
            None
        }
    };
    let codex_fut = async {
        if enabled.codex {
            Some(codex::fetch(client).await)
        } else {
            None
        }
    };

    let (claude_snap, agy_snap, codex_snap) = tokio::join!(claude_fut, agy_fut, codex_fut);

    let mut out = Vec::new();
    if let Some(s) = claude_snap {
        out.push(s);
    }
    if let Some(s) = agy_snap {
        out.push(s);
    }
    if enabled.gemini_web {
        out.push(gemini_snap);
    }
    if let Some(s) = codex_snap {
        out.push(s);
    }
    out
}
