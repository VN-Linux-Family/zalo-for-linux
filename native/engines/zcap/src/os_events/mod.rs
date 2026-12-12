//! Session lock/unlock and suspend/resume notifications.

use std::time::Duration;

use ashpd::zbus::{Connection, Proxy};
use serde_json::json;

use crate::{log, protocol::Writer};

/// Poll logind properties and forward `cap:osEvent` codes used by `ZaloCap`:
/// 0 = locked, 1 = unlocked, 4 = suspending, 5 = resumed.
pub fn spawn(writer: Writer) {
    std::thread::Builder::new()
        .name("zcap-os-events".into())
        .spawn(move || {
            let Ok(connection) = crate::runtime::block_on(Connection::system()) else {
                log::warn("logind unavailable; OS events disabled");
                return;
            };
            let manager = match crate::runtime::block_on(Proxy::new(
                &connection,
                "org.freedesktop.login1",
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
            )) {
                Ok(proxy) => proxy,
                Err(error) => {
                    log::warn(format!("logind manager unavailable: {error}"));
                    return;
                }
            };
            let path: String =
                match crate::runtime::block_on(manager.call("GetSession", &("auto",))) {
                    Ok((path,)) => {
                        let path: ashpd::zbus::OwnedObjectPath = path;
                        path.as_str().to_owned()
                    }
                    Err(error) => {
                        log::warn(format!("logind session unavailable: {error}"));
                        return;
                    }
                };
            let session = match crate::runtime::block_on(Proxy::new(
                &connection,
                "org.freedesktop.login1",
                path.as_str(),
                "org.freedesktop.login1.Session",
            )) {
                Ok(proxy) => proxy,
                Err(error) => {
                    log::warn(format!("logind session proxy unavailable: {error}"));
                    return;
                }
            };

            let mut locked = false;
            let mut sleeping = false;
            loop {
                let next_locked: bool =
                    crate::runtime::block_on(session.get_property("LockedHint")).unwrap_or(locked);
                if next_locked != locked {
                    locked = next_locked;
                    let code = if locked { "0" } else { "1" };
                    log::info(format!("OS event {code}"));
                    writer.send("cap:osEvent", json!(code));
                }

                let next_sleeping: bool =
                    crate::runtime::block_on(manager.get_property("PreparingForSleep"))
                        .unwrap_or(sleeping);
                if next_sleeping != sleeping {
                    sleeping = next_sleeping;
                    let code = if sleeping { "4" } else { "5" };
                    log::info(format!("OS event {code}"));
                    writer.send("cap:osEvent", json!(code));
                }

                std::thread::sleep(Duration::from_secs(1));
            }
        })
        .ok();
}
