//! Flatpak `FileTransfer` portal retrieval.

use anyhow::{Context, Result};
use ashpd::zbus::zvariant::Variant;
use ashpd::zbus::{Connection, Proxy};
use std::collections::HashMap;

/// Read the paths the portal authorized for a drag/paste transfer token.
pub fn retrieve(key: &str) -> Result<Vec<String>> {
    crate::runtime::block_on(async {
        let connection = Connection::session().await.context("connect session bus")?;
        let proxy = Proxy::new(
            &connection,
            "org.freedesktop.portal.Documents",
            "/org/freedesktop/portal/documents",
            "org.freedesktop.portal.FileTransfer",
        )
        .await
        .context("create FileTransfer proxy")?;
        let options: HashMap<String, Variant<'_>> = HashMap::new();
        let (files,): (Vec<String>,) = proxy
            .call("RetrieveFiles", &(key, options))
            .await
            .context("RetrieveFiles")?;
        Ok(files)
    })
}
