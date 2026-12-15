//! Bluetooth LE transport for macOS (CoreBluetooth) and Windows (WinRT), through `btleplug`. Linux talks
//! to BlueZ directly (`ble.rs`); the GATT layout both use is in `ble_gatt.rs`.
//!
//! Discovery listens for advertisements and uses the backend identifier:
//! a CoreBluetooth UUID on macOS and a Bluetooth address on Windows.
use super::ble_gatt::{INDICATE, MAX_REPLY, PACKET, SERVICE, WRITE};
use super::{DEFAULT_TIMEOUT, Transport};
use crate::{DeviceRegistry, MachineError};
use btleplug::api::{
    Central as _, CentralEvent, CentralState, Characteristic, Manager as _, Peripheral as _,
    ScanFilter, WriteType,
};
use btleplug::platform::{Adapter, Manager, Peripheral};
use futures_util::{FutureExt, StreamExt, stream::BoxStream};
use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// How long the adapter may take to report that it is on and usable.
const ADAPTER_WAIT: Duration = Duration::from_secs(3);
/// How long discovery listens for advertisements.
const SCAN: Duration = Duration::from_secs(5);
/// How long opening waits for the chosen cutter to advertise.
const FIND: Duration = Duration::from_secs(10);
const CONNECT: Duration = Duration::from_secs(20);
const DISCONNECT: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(200);

fn error(context: &str, err: impl std::fmt::Display) -> MachineError {
    MachineError::Transport(format!("Bluetooth LE {context}: {err}"))
}

/// The process's one link to the system Bluetooth stack. `btleplug` starts a thread and
/// a CoreBluetooth manager for every adapter it hands out and never stops them, so the
/// adapter is made once and kept. Its events arrive on tasks of the runtime, which has
/// a worker thread of its own to keep them moving between our calls.
struct Central {
    runtime: tokio::runtime::Runtime,
    adapter: Adapter,
    /// Held while a scan runs: the adapter has one scan, and whoever stops it stops it
    /// for everyone.
    scan: Mutex<()>,
    /// Identifiers of the cutters with an open transport.
    open: Mutex<HashSet<String>>,
}

/// One cutter, kept for a transport's whole life: a second transport to the same cutter
/// would share its connection, and closing either would cut off the other's job.
struct Reservation {
    central: Arc<Central>,
    id: String,
}

impl Reservation {
    fn take(central: &Arc<Central>, id: &str) -> Result<Self, MachineError> {
        let id = id.to_ascii_lowercase();
        let taken = central
            .open
            .lock()
            .map_err(|_| unusable())?
            .insert(id.clone());
        if !taken {
            return Err(MachineError::Transport(format!(
                "Bluetooth LE cutter {id} is in use by another job"
            )));
        }
        Ok(Self {
            central: Arc::clone(central),
            id,
        })
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Ok(mut open) = self.central.open.lock() {
            open.remove(&self.id);
        }
    }
}

fn unusable() -> MachineError {
    MachineError::Transport("Bluetooth LE state is unusable".into())
}

static CENTRAL: Mutex<Option<Arc<Central>>> = Mutex::new(None);

/// The shared central, made on first use. A failure (Bluetooth not allowed yet, no
/// adapter) is not kept, so the next call tries again.
fn central() -> Result<Arc<Central>, MachineError> {
    super::ensure_blocking_context()?;
    let mut slot = CENTRAL.lock().map_err(|_| unusable())?;
    if let Some(central) = slot.as_ref() {
        return Ok(Arc::clone(central));
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(|e| error("runtime", e))?;
    let adapter = runtime.block_on(async {
        Manager::new()
            .await
            .map_err(|e| error("manager", e))?
            .adapters()
            .await
            .map_err(|e| error("adapter", e))?
            .into_iter()
            .next()
            .ok_or_else(|| MachineError::Transport("No Bluetooth adapter found".into()))
    })?;
    let central = Arc::new(Central {
        runtime,
        adapter,
        scan: Mutex::new(()),
        open: Mutex::new(HashSet::new()),
    });
    *slot = Some(Arc::clone(&central));
    Ok(central)
}

/// Wait for the adapter to be powered on.
async fn powered_on(adapter: &Adapter) -> Result<(), MachineError> {
    let deadline = Instant::now() + ADAPTER_WAIT;
    loop {
        match adapter
            .adapter_state()
            .await
            .map_err(|e| error("adapter state", e))?
        {
            CentralState::PoweredOn => return Ok(()),
            CentralState::PoweredOff => {
                return Err(MachineError::Transport("Bluetooth is turned off".into()));
            }
            // Also what the system reports while it has not allowed the app to use Bluetooth.
            CentralState::Unknown if Instant::now() >= deadline => {
                return Err(MachineError::Transport(
                    "Bluetooth is not available. If the system has just asked whether this app may use Bluetooth, allow it and try again; otherwise turn Bluetooth on and allow this app in the system privacy settings".into(),
                ));
            }
            CentralState::Unknown => tokio::time::sleep(POLL).await,
        }
    }
}

/// The catalog id of the Bluetooth-capable cutter an advertised name belongs to.
fn cutter_model(name: &str) -> Option<String> {
    let caps = DeviceRegistry::builtin().by_firmware(name)?;
    (caps.bluetooth == Some(true)).then(|| caps.id.clone())
}

async fn advertised_name(peripheral: &Peripheral) -> Option<String> {
    let properties = peripheral.properties().await.ok().flatten()?;
    properties.local_name.or(properties.advertisement_name)
}

/// Nearby devices whose advertised names match a known Bluetooth-capable cutter.
/// Returns (identifier, model id, display name). Listens for a few seconds; no
/// connection is made and no cutter commands are sent. The cutter service itself
/// is checked when the device is opened.
pub fn list_ble_devices() -> Result<Vec<(String, String, String)>, MachineError> {
    let central = central()?;
    let adapter = &central.adapter;
    let _scan = central.scan.lock().map_err(|_| unusable())?;
    central.runtime.block_on(async {
        powered_on(adapter).await?;
        // The adapter remembers every device it has ever seen, so only the ones heard
        // during this scan are offered.
        let mut events = adapter.events().await.map_err(|e| error("discovery", e))?;
        adapter
            .start_scan(ScanFilter::default())
            .await
            .map_err(|e| error("discovery", e))?;
        let mut heard = HashSet::new();
        let until = tokio::time::Instant::now() + SCAN;
        while let Ok(Some(event)) = tokio::time::timeout_at(until, events.next()).await {
            if let CentralEvent::DeviceDiscovered(id) | CentralEvent::DeviceUpdated(id) = event {
                heard.insert(id);
            }
        }
        let peripherals = adapter.peripherals().await;
        let _ = adapter.stop_scan().await;
        let mut found = Vec::new();
        for peripheral in peripherals.map_err(|e| error("discovery", e))? {
            if !heard.contains(&peripheral.id()) {
                continue;
            }
            let Some(name) = advertised_name(&peripheral).await else {
                continue;
            };
            if let Some(model) = cutter_model(&name) {
                found.push((peripheral.id().to_string(), model, name));
            }
        }
        Ok(found)
    })
}

/// Listen until the device with this identifier advertises. The adapter remembers
/// devices from earlier scans, and one of those may be off or gone by now.
async fn find(adapter: &Adapter, id: &str) -> Result<Peripheral, MachineError> {
    let mut events = adapter.events().await.map_err(|e| error("discovery", e))?;
    adapter
        .start_scan(ScanFilter::default())
        .await
        .map_err(|e| error("discovery", e))?;
    let until = tokio::time::Instant::now() + FIND;
    let found = loop {
        match tokio::time::timeout_at(until, events.next()).await {
            Ok(Some(
                CentralEvent::DeviceDiscovered(heard) | CentralEvent::DeviceUpdated(heard),
            )) if heard.to_string().eq_ignore_ascii_case(id) => {
                break adapter
                    .peripheral(&heard)
                    .await
                    .map_err(|e| error("discovery", e));
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => {
                break Err(MachineError::Transport(format!(
                    "Bluetooth LE cutter {id} was not found; check that it is on, in range and not connected to another app"
                )));
            }
        }
    };
    let _ = adapter.stop_scan().await;
    found
}

/// Connect, locate the cutter service and subscribe to its replies.
async fn connect(
    peripheral: &Peripheral,
) -> Result<(Characteristic, BoxStream<'static, Vec<u8>>), MachineError> {
    if !peripheral
        .is_connected()
        .await
        .map_err(|e| error("connection", e))?
    {
        peripheral
            .connect()
            .await
            .map_err(|e| error("connect", e))?;
    }
    peripheral
        .discover_services()
        .await
        .map_err(|e| error("services", e))?;
    let mut writer = None;
    let mut reader = None;
    for ch in peripheral.characteristics() {
        if ch.service_uuid.to_string() != SERVICE {
            continue;
        }
        let id = ch.uuid.to_string();
        if id == WRITE {
            writer = Some(ch);
        } else if id == INDICATE {
            reader = Some(ch);
        }
    }
    let writer = writer.ok_or_else(|| {
        MachineError::Transport("Bluetooth LE cutter write characteristic not found".into())
    })?;
    let reader = reader.ok_or_else(|| {
        MachineError::Transport("Bluetooth LE cutter response characteristic not found".into())
    })?;
    // Take the stream before subscribing, so no reply is missed.
    let stream = peripheral
        .notifications()
        .await
        .map_err(|e| error("subscribe", e))?;
    peripheral
        .subscribe(&reader)
        .await
        .map_err(|e| error("subscribe", e))?;
    let reply = reader.uuid;
    let notifications = stream
        .filter_map(move |n| std::future::ready((n.uuid == reply).then_some(n.value)))
        .boxed();
    Ok((writer, notifications))
}

/// A BLE command stream, constructed only after locating the verified GATT service.
pub struct BleTransport {
    central: Arc<Central>,
    // Given up once the disconnect has run, which is when the cutter is free again.
    reservation: Option<Reservation>,
    peripheral: Peripheral,
    writer: Characteristic,
    notifications: BoxStream<'static, Vec<u8>>,
    pending: VecDeque<u8>,
    name: String,
}

impl BleTransport {
    /// Open a cutter by the identifier discovery returned and subscribe before writing.
    pub fn open(address: &str) -> Result<Self, MachineError> {
        let id = address.trim();
        let central = central()?;
        let reservation = Reservation::take(&central, id)?;
        let peripheral = {
            let _scan = central.scan.lock().map_err(|_| unusable())?;
            central.runtime.block_on(async {
                powered_on(&central.adapter).await?;
                find(&central.adapter, id).await
            })?
        };
        let (peripheral, writer, notifications) = central.runtime.block_on(async {
            match tokio::time::timeout(CONNECT, connect(&peripheral)).await {
                Ok(Ok((writer, notifications))) => Ok((peripheral, writer, notifications)),
                Ok(Err(e)) => {
                    let _ = tokio::time::timeout(DISCONNECT, peripheral.disconnect()).await;
                    Err(e)
                }
                Err(_) => {
                    let _ = tokio::time::timeout(DISCONNECT, peripheral.disconnect()).await;
                    Err(MachineError::Transport(
                        "Bluetooth LE connection timed out".into(),
                    ))
                }
            }
        })?;
        Ok(Self {
            central,
            reservation: Some(reservation),
            peripheral,
            writer,
            notifications,
            pending: VecDeque::new(),
            name: format!("Bluetooth LE {id}"),
        })
    }
}

impl Drop for BleTransport {
    fn drop(&mut self) {
        // The connection belongs to this process: release the cutter for the next job
        // or another app. Blocking here from inside a runtime would panic.
        if tokio::runtime::Handle::try_current().is_err() {
            let _ = self.central.runtime.block_on(async {
                tokio::time::timeout(DISCONNECT, self.peripheral.disconnect()).await
            });
        } else {
            let peripheral = self.peripheral.clone();
            let reservation = self.reservation.take();
            self.central.runtime.spawn(async move {
                let _ = tokio::time::timeout(DISCONNECT, peripheral.disconnect()).await;
                drop(reservation);
            });
        }
    }
}

impl Transport for BleTransport {
    fn write(&mut self, data: &[u8]) -> Result<usize, MachineError> {
        super::ensure_blocking_context()?;
        // Commands are answered one at a time: anything still unread is the late answer
        // to an earlier one, and would be taken for the answer to this one.
        self.pending.clear();
        while self.notifications.next().now_or_never().flatten().is_some() {}
        for chunk in data.chunks(PACKET) {
            self.central
                .runtime
                .block_on(async {
                    tokio::time::timeout(
                        DEFAULT_TIMEOUT,
                        self.peripheral
                            .write(&self.writer, chunk, WriteType::WithResponse),
                    )
                    .await
                })
                .map_err(|_| {
                    MachineError::Transport(
                        "Bluetooth LE write timed out; data may have been partially sent. Check the cutter before retrying.".into(),
                    )
                })?
                .map_err(|e| error("write; data may have been partially sent", e))?;
        }
        Ok(data.len())
    }
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, MachineError> {
        self.read_timeout(buf, DEFAULT_TIMEOUT)
    }
    fn read_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, MachineError> {
        super::ensure_blocking_context()?;
        if self.pending.is_empty() && !buf.is_empty() {
            let next = self
                .central
                .runtime
                .block_on(async { tokio::time::timeout(timeout, self.notifications.next()).await });
            match next {
                Ok(Some(bytes)) if bytes.len() <= MAX_REPLY => self.pending.extend(bytes),
                Ok(Some(_)) => {
                    return Err(MachineError::Transport(
                        "Bluetooth LE reply too large".into(),
                    ));
                }
                Ok(None) => {
                    return Err(MachineError::Transport(
                        "Bluetooth LE notification stream closed".into(),
                    ));
                }
                #[cfg(target_os = "windows")]
                Err(_) => {
                    return Err(MachineError::Transport(
                        "Bluetooth LE cutter reply timed out; check the cutter before retrying."
                            .into(),
                    ));
                }
                #[cfg(not(target_os = "windows"))]
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.pending.len());
        for byte in buf.iter_mut().take(n) {
            if let Some(value) = self.pending.pop_front() {
                *byte = value;
            }
        }
        Ok(n)
    }
    fn describe(&self) -> String {
        self.name.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::cutter_model;

    #[test]
    fn only_bluetooth_capable_cutters_are_offered() {
        // An advertised name carries more than the model, and the longest match wins.
        assert_eq!(
            cutter_model("CAMEO 5 PLUS-1A2B").as_deref(),
            Some("cameo-5-plus")
        );
        // The first Portrait has no radio; an unrelated device is not a cutter.
        assert_eq!(cutter_model("Portrait"), None);
        assert_eq!(cutter_model("Kitchen speaker"), None);
    }
}
