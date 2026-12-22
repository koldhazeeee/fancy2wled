//! Joining the stored Wi-Fi network under the same name as before.

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::ipv4;
use esp_idf_svc::mdns::EspMdns;
use esp_idf_svc::netif::{EspNetif, NetifConfiguration, NetifStack};
use esp_idf_svc::wifi::{
    AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi, PowerSaveMode, WifiDeviceId, WifiDriver,
};

use crate::{HOSTNAME, Res, VERSION};

pub(crate) type Wifi = BlockingWifi<EspWifi<'static>>;

/// Connects and waits for an address. The Wi-Fi driver is given no flash storage, so it writes nothing.
pub(crate) fn join(modem: Modem<'static>, events: &EspSystemEventLoop, ssid: &str, password: &str) -> Res<Wifi> {
    let driver = WifiDriver::new(modem, events.clone(), None)?;
    let station = EspNetif::new_with_conf(&NetifConfiguration {
        ip_configuration: Some(ipv4::Configuration::Client(ipv4::ClientConfiguration::DHCP(
            ipv4::DHCPClientSettings {
                hostname: Some(HOSTNAME.try_into().map_err(|_| "hostname too long")?),
            },
        ))),
        ..NetifConfiguration::wifi_default_client()
    })?;
    let access_point = EspNetif::new(NetifStack::Ap)?;
    let mut wifi = BlockingWifi::wrap(EspWifi::wrap_all(driver, station, access_point)?, events.clone())?;
    // the C++ firmware required WPA2 or better for a network with a password
    let auth_method = if password.is_empty() {
        AuthMethod::None
    } else {
        AuthMethod::WPA2Personal
    };
    wifi.set_configuration(&Configuration::Client(ClientConfiguration {
        ssid: ssid.try_into().map_err(|_| "the network name is too long")?,
        password: password.try_into().map_err(|_| "the Wi-Fi password is too long")?,
        auth_method,
        ..ClientConfiguration::default()
    }))?;
    wifi.start()?;
    // modem sleep would lose broadcast frames
    wifi.wifi_mut().set_power_save(PowerSaveMode::None)?;
    wifi.connect()?;
    wifi.wait_netif_up()?;
    Ok(wifi)
}

/// The board's id, from its MAC address.
pub(crate) fn device_id(wifi: &Wifi) -> Res<String> {
    let mac = wifi.wifi().get_mac(WifiDeviceId::Sta)?;
    Ok(String::from_utf8_lossy(&fwb_core::ident::device_id(mac)).into_owned())
}

/// `fancy2wled.local` and the services Home Assistant looks for.
pub(crate) fn announce(id: &str) -> Res<EspMdns> {
    let mut mdns = EspMdns::take()?;
    mdns.set_hostname(HOSTNAME)?;
    mdns.add_service(None, "_http", "_tcp", 80, &[])?;
    mdns.add_service(None, "_fancy2wled", "_tcp", 80, &[("id", id), ("ver", VERSION)])?;
    Ok(mdns)
}
