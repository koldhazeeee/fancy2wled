//! Wi-Fi: the stored network under the same name as before, or the setup access point with its captive portal. The
//! driver is given no flash storage, so it writes nothing to the settings area.

use std::net::{Ipv4Addr, UdpSocket};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::ipv4;
use esp_idf_svc::netif::{EspNetif, NetifConfiguration};
use esp_idf_svc::wifi::{
    AccessPointConfiguration, AuthMethod, ClientConfiguration, Configuration, EspWifi, PowerSaveMode, WifiDeviceId,
    WifiDriver,
};
use fwb_core::dns;

use crate::{HOSTNAME, Res};

/// The setup access point.
pub(crate) const AP_SSID: &str = "Fancy2WLED-Setup";
/// Its address: not .1 (usually a router) and not in the low subnets routers use.
pub(crate) const AP_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 5, 5);
/// How long the stored network is waited for before the setup access point opens.
const JOIN_WAIT: Duration = Duration::from_secs(20);

/// The network joined, as the status shows it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Link {
    pub(crate) connected: bool,
    pub(crate) ssid: String,
    pub(crate) address: Option<Ipv4Addr>,
    pub(crate) rssi: i32,
    pub(crate) channel: u8,
}

pub(crate) struct Radio(Mutex<EspWifi<'static>>);

fn client(ssid: &str, password: &str) -> Res<ClientConfiguration> {
    // the C++ firmware required WPA2 or better for a network with a password
    let auth_method = if password.is_empty() {
        AuthMethod::None
    } else {
        AuthMethod::WPA2Personal
    };
    Ok(ClientConfiguration {
        ssid: ssid.try_into().map_err(|_| "the network name is too long")?,
        password: password.try_into().map_err(|_| "the Wi-Fi password is too long")?,
        auth_method,
        ..ClientConfiguration::default()
    })
}

impl Radio {
    pub(crate) fn new(modem: Modem<'static>, events: &EspSystemEventLoop) -> Res<Self> {
        let driver = WifiDriver::new(modem, events.clone(), None)?;
        let station = EspNetif::new_with_conf(&NetifConfiguration {
            ip_configuration: Some(ipv4::Configuration::Client(ipv4::ClientConfiguration::DHCP(
                ipv4::DHCPClientSettings {
                    hostname: Some(HOSTNAME.try_into().map_err(|_| "hostname too long")?),
                },
            ))),
            ..NetifConfiguration::wifi_default_client()
        })?;
        let access_point = EspNetif::new_with_conf(&NetifConfiguration {
            ip_configuration: Some(ipv4::Configuration::Router(ipv4::RouterConfiguration {
                subnet: ipv4::Subnet {
                    gateway: AP_IP,
                    mask: ipv4::Mask(24),
                },
                dhcp_enabled: true,
                dns: Some(AP_IP),
                secondary_dns: None,
            })),
            ..NetifConfiguration::wifi_default_router()
        })?;
        Ok(Self(Mutex::new(EspWifi::wrap_all(driver, station, access_point)?)))
    }

    fn wifi(&self) -> MutexGuard<'_, EspWifi<'static>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The board's id, from its MAC address.
    pub(crate) fn device_id(&self) -> Res<String> {
        let mac = self.wifi().driver().get_mac(WifiDeviceId::Sta)?;
        Ok(String::from_utf8_lossy(&fwb_core::ident::device_id(mac)).into_owned())
    }

    /// Joins the stored network, calling `waiting` meanwhile; false when it did not work in time.
    pub(crate) fn join(&self, ssid: &str, password: &str, waiting: &mut dyn FnMut()) -> Res<bool> {
        {
            let mut wifi = self.wifi();
            wifi.set_configuration(&Configuration::Client(client(ssid, password)?))?;
            wifi.start()?;
            // modem sleep would lose broadcast frames
            wifi.driver_mut().set_power_save(PowerSaveMode::None)?;
            wifi.connect()?;
        }
        let start = Instant::now();
        let mut tried = Instant::now();
        while start.elapsed() < JOIN_WAIT {
            if self.link().connected {
                return Ok(true);
            }
            if tried.elapsed() >= Duration::from_secs(5) {
                tried = Instant::now();
                self.reconnect();
            }
            waiting();
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(false)
    }

    /// Opens the setup access point. The station stays on, so the page can scan and a stored network can come back.
    pub(crate) fn open_access_point(&self, ssid: &str, password: &str) -> Res<()> {
        let mut wifi = self.wifi();
        if wifi.is_started().unwrap_or(false) {
            wifi.stop()?;
        }
        let access_point = AccessPointConfiguration {
            ssid: AP_SSID.try_into().map_err(|_| "name too long")?,
            auth_method: AuthMethod::None, // only exists during setup
            channel: 1,
            max_connections: 4,
            ..AccessPointConfiguration::default()
        };
        wifi.set_configuration(&Configuration::Mixed(client(ssid, password)?, access_point))?;
        wifi.start()?;
        if !ssid.is_empty()
            && let Err(error) = wifi.connect()
        {
            log::warn!("joining the stored network: {error}");
        }
        Ok(())
    }

    /// Tries the stored network again; a failure is just tried again later.
    pub(crate) fn reconnect(&self) {
        let mut wifi = self.wifi();
        // joined and only waiting for an address: asking again would start over
        if wifi.is_connected().unwrap_or(false) {
            return;
        }
        if let Err(error) = wifi.connect() {
            log::debug!("reconnect: {error}");
        }
    }

    fn read_link(wifi: &EspWifi<'static>) -> Link {
        let address = wifi
            .sta_netif()
            .get_ip_info()
            .ok()
            .map(|i| i.ip)
            .filter(|ip| !ip.is_unspecified());
        let connected = wifi.is_connected().unwrap_or(false) && address.is_some();
        let station = connected.then(|| wifi.driver().get_ap_info().ok()).flatten();
        Link {
            connected,
            ssid: station.as_ref().map_or_default(|s| s.ssid.to_string()),
            address,
            rssi: station.as_ref().map_or(0, |s| i32::from(s.signal_strength)),
            channel: station.as_ref().map_or(0, |s| s.channel),
        }
    }

    /// The network as it is now.
    pub(crate) fn link(&self) -> Link {
        Self::read_link(&self.wifi())
    }

    /// As [`Radio::link`], or nothing while a scan holds the radio.
    pub(crate) fn link_if_free(&self) -> Option<Link> {
        match self.0.try_lock() {
            Ok(wifi) => Some(Self::read_link(&wifi)),
            Err(TryLockError::Poisoned(wifi)) => Some(Self::read_link(&wifi.into_inner())),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// Network names in reach (takes a few seconds).
    pub(crate) fn scan(&self) -> Vec<String> {
        match self.wifi().scan() {
            Ok(found) => found.iter().map(|a| a.ssid.to_string()).collect(),
            Err(error) => {
                log::warn!("scan: {error}");
                Vec::new()
            }
        }
    }
}

/// Every name is the board, so whatever a phone tries leads to the setup page.
pub(crate) fn captive_portal() -> Res<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 53))?;
    std::thread::Builder::new().stack_size(4096).spawn(move || {
        let mut query = [0; 512];
        let mut reply = [0; dns::MAX_REPLY];
        loop {
            let Ok((length, from)) = socket.recv_from(&mut query) else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let asked = query.get(..length).unwrap_or_default();
            if let Some(answer) = dns::answer(asked, AP_IP.octets(), &mut reply).and_then(|n| reply.get(..n))
                && let Err(error) = socket.send_to(answer, from)
            {
                log::debug!("name reply: {error}");
            }
        }
    })?;
    Ok(())
}
