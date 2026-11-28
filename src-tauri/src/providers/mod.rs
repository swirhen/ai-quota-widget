pub mod antigravity;
pub mod claude;

use crate::models::ProviderSnapshot;
use reqwest::Client;

pub async fn fetch_all(client: &Client) -> Vec<ProviderSnapshot> {
    let (claude_snap, agy_snap) = tokio::join!(claude::fetch(client), antigravity::fetch(client));
    vec![claude_snap, agy_snap]
}
