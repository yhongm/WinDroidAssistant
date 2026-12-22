use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WebViewPage {
    pub title: String,
    pub url: String,
    pub kind: String,
    pub debugger_url: String,
}
