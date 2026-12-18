//! The machine shutting down, as logind tells it before anything is stopped (its
//! `PrepareForShutdown` signal, what Electron's `powerMonitor` calls `shutdown`): the app quits
//! then (`aspen_gpui::background::terminated`), so that the close the desktop may ask of its window
//! next does not hide it instead. A system without logind says nothing, and its SIGTERM
//! ([`crate::terminated`]) quits the app.

use futures::stream::{self, BoxStream, StreamExt as _};
use zbus::{Connection, Proxy};

/// Each shutdown beginning from now on, on the system's bus.
pub fn listen() -> BoxStream<'static, ()> {
    stream::once(async {
        let shutdowns = match Connection::system().await {
            Ok(system) => told_by(&system).await,
            Err(error) => Err(error),
        };
        shutdowns.unwrap_or_else(|error| {
            log::info!("a shutdown will be heard of by SIGTERM alone: {error}");
            stream::empty().boxed()
        })
    })
    .flatten()
    .boxed()
}

/// Each shutdown the logind on `bus` says begins. It says a shutdown was called off by the same
/// signal, holding `false`.
async fn told_by(bus: &Connection) -> zbus::Result<BoxStream<'static, ()>> {
    let logind = Proxy::new(
        bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let signals = logind.receive_signal("PrepareForShutdown").await?;
    Ok(signals
        .filter_map(|signal| async move {
            match signal.body().deserialize::<bool>() {
                Ok(begins) => begins.then_some(()),
                Err(error) => {
                    log::warn!("logind's word of a shutdown does not read: {error}");
                    None
                }
            }
        })
        .boxed())
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;
    use futures::stream::StreamExt as _;
    use std::io::{BufRead as _, BufReader};
    use std::process::{Child, Command, Stdio};
    use zbus::connection::Builder;

    /// A bus of the test's own, ended with it.
    struct Bus {
        daemon: Child,
        address: String,
    }

    impl Bus {
        fn start() -> Bus {
            let mut daemon = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--nopidfile", "--print-address"])
                .stdout(Stdio::piped())
                .spawn()
                .expect("dbus-daemon, which every Linux desktop has, starts");
            let mut address = String::new();
            BufReader::new(daemon.stdout.take().unwrap())
                .read_line(&mut address)
                .unwrap();
            Bus {
                daemon,
                address: address.trim().to_owned(),
            }
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    /// A shutdown begun is told, and one called off is not. Nothing here reaches the machine's own
    /// bus: logind is the test's, on a bus of the test's.
    #[test]
    fn a_shutdown_that_begins_is_told_and_one_called_off_is_not() {
        let bus = Bus::start();
        block_on(async {
            let logind = Builder::address(bus.address.as_str())
                .unwrap()
                .name("org.freedesktop.login1")
                .unwrap()
                .build()
                .await
                .unwrap();
            let app = Builder::address(bus.address.as_str())
                .unwrap()
                .build()
                .await
                .unwrap();
            let mut shutdowns = super::told_by(&app).await.unwrap();
            for begins in [false, true] {
                logind
                    .emit_signal(
                        None::<&str>,
                        "/org/freedesktop/login1",
                        "org.freedesktop.login1.Manager",
                        "PrepareForShutdown",
                        &begins,
                    )
                    .await
                    .unwrap();
                if !begins {
                    // The bus hands the app this signal before its answer to the app's own call.
                    app.call_method(
                        Some("org.freedesktop.DBus"),
                        "/org/freedesktop/DBus",
                        Some("org.freedesktop.DBus.Peer"),
                        "Ping",
                        &(),
                    )
                    .await
                    .unwrap();
                    let told = futures::poll!(shutdowns.next());
                    assert!(told.is_pending(), "a shutdown called off was told");
                }
            }
            assert_eq!(shutdowns.next().await, Some(()));
        });
    }
}
