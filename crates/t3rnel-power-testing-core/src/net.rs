//! Which network addresses the engine may talk to.

use crate::EnvironmentTag;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// An IPv4 address written as IPv6 (`::ffff:10.0.0.1`) is judged as the IPv4 address it is.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    }
}

pub fn check_ip_allowed(
    ip: IpAddr,
    env: EnvironmentTag,
    block_private_non_local: bool,
) -> Result<(), String> {
    match canonical(ip) {
        IpAddr::V4(v4) => {
            if v4.is_link_local() {
                return Err(format!("link-local address blocked: {}", ip));
            }
            if v4.is_multicast() || v4.is_broadcast() || v4.is_unspecified() {
                return Err(format!("special-use IPv4 address blocked: {}", ip));
            }
            if block_private_non_local
                && env != EnvironmentTag::Local
                && (v4.is_private() || v4.is_loopback() || is_cgnat_v4(v4))
            {
                return Err(format!(
                    "private/loopback address '{}' blocked on {:?} target",
                    ip, env
                ));
            }
        }
        IpAddr::V6(v6) => {
            if (v6.segments()[0] & 0xffc0) == 0xfe80 {
                return Err(format!("link-local IPv6 address blocked: {}", ip));
            }
            if v6.is_multicast() || v6.is_unspecified() {
                return Err(format!("special-use IPv6 address blocked: {}", ip));
            }
            if block_private_non_local
                && env != EnvironmentTag::Local
                && (v6.is_loopback() || v6.is_unique_local())
            {
                return Err(format!(
                    "private/loopback IPv6 '{}' blocked on {:?} target",
                    ip, env
                ));
            }
        }
    }
    Ok(())
}

/// Only addresses that belong to the public internet: everything [`check_ip_allowed`] refuses for a production
/// target, and also the ranges that are reserved, or that carry an IPv4 address inside an IPv6 one.
pub fn check_public_ip(ip: IpAddr) -> Result<(), String> {
    check_ip_allowed(ip, EnvironmentTag::Production, true)?;
    let reserved = match canonical(ip) {
        IpAddr::V4(v4) => is_reserved_v4(v4),
        IpAddr::V6(v6) => is_reserved_v6(v6),
    };
    if reserved {
        return Err(format!("reserved address blocked: {}", ip));
    }
    Ok(())
}

fn is_cgnat_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 100 && (o[1] & 0xc0) == 64
}

fn is_reserved_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 0
        || o[0] >= 240
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 198 && (o[1] & 0xfe) == 18)
        || v4.is_documentation()
}

fn is_reserved_v6(v6: Ipv6Addr) -> bool {
    let s = v6.segments();
    // Global unicast is 2000::/3. Inside it: 6to4 and Teredo carry an IPv4 address, 2001:db8::/32 is for documentation.
    (s[0] & 0xe000) != 0x2000
        || s[0] == 0x2002
        || (s[0] == 0x2001 && s[1] == 0)
        || (s[0] == 0x2001 && s[1] == 0x0db8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn public(ip: &str) -> bool {
        check_public_ip(ip.parse().unwrap()).is_ok()
    }

    #[test]
    fn public_addresses_are_allowed() {
        for ip in ["1.1.1.1", "93.184.216.34", "100.63.0.1", "172.32.0.1", "2606:4700::1111"] {
            assert!(public(ip), "{ip}");
        }
    }

    #[test]
    fn every_kind_of_inside_address_is_refused() {
        for ip in [
            "127.0.0.1", "127.9.9.9", "10.0.0.38", "172.16.0.1", "172.31.255.255", "192.168.1.1", "100.64.0.1",
            "100.127.255.255", "169.254.169.254", "0.0.0.0", "0.1.2.3", "255.255.255.255", "224.0.0.1", "240.0.0.1",
            "192.0.0.192", "192.0.2.1", "198.18.0.1", "198.19.255.255", "::1", "::", "fe80::1", "fc00::1", "fd00:ec2::254",
            "ff02::1", "::ffff:127.0.0.1", "::ffff:10.0.0.1", "64:ff9b::7f00:1", "2002:7f00:1::", "2001:0:1::", "2001:db8::1",
        ] {
            assert!(!public(ip), "{ip}");
        }
    }
}
