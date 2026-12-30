//! Which addresses an audit may touch: public websites on their usual ports, and nothing inside a network.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use t3rnel_power_testing_core::net::check_public_ip;
use url::{Host, Url};

/// The rule in force. The program only ever uses [`AddressPolicy::default`]; no job and no option can change it.
#[derive(Debug, Clone, Default)]
pub struct AddressPolicy {
    test_ports: Option<Arc<Vec<u16>>>,
}

impl AddressPolicy {
    /// For this crate's own tests: sites named `*.test` live on this machine, on these ports and no others.
    #[doc(hidden)]
    pub fn local_test_sites(ports: Vec<u16>) -> Self {
        Self { test_ports: Some(Arc::new(ports)) }
    }

    pub(crate) fn chrome_flags(&self) -> Vec<String> {
        match self.test_ports {
            Some(_) => vec!["--host-resolver-rules=MAP *.test 127.0.0.1".into()],
            None => vec![],
        }
    }

    fn port_allowed(&self, url: &Url) -> bool {
        let port = url.port_or_known_default();
        match &self.test_ports {
            Some(ports) => port.is_some_and(|p| ports.contains(&p)),
            None => matches!(port, Some(80 | 443)),
        }
    }

    /// `ip` is where a connection really went; the port was judged with the address it belongs to.
    pub(crate) fn ip_allowed(&self, ip: IpAddr) -> bool {
        match &self.test_ports {
            Some(_) => ip == IpAddr::V4(Ipv4Addr::LOCALHOST),
            None => check_public_ip(ip).is_ok(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("only http and https addresses are allowed")]
    Scheme,
    #[error("only ports 80 and 443 are allowed")]
    Port,
    #[error("addresses with a user name or password are not allowed")]
    Credentials,
    #[error("the address is not on the public internet")]
    NotPublic,
    #[error("the name does not exist")]
    Unknown,
}

/// What each name pointed to, or why it may not be used.
type Names = HashMap<String, Result<Vec<IpAddr>, Refusal>>;

/// Checks addresses, and remembers what a name pointed to for as long as one audit lasts.
#[derive(Clone)]
pub struct Guard {
    policy: AddressPolicy,
    names: Arc<Mutex<Names>>,
}

impl Guard {
    pub fn new(policy: AddressPolicy) -> Self {
        Self { policy, names: Arc::default() }
    }

    pub fn policy(&self) -> &AddressPolicy {
        &self.policy
    }

    /// Everything that can be judged without asking the name server.
    fn check_form(&self, url: &Url) -> Result<(), Refusal> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Refusal::Scheme);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Refusal::Credentials);
        }
        if !self.policy.port_allowed(url) {
            return Err(Refusal::Port);
        }
        Ok(())
    }

    pub async fn check(&self, url: &Url) -> Result<(), Refusal> {
        self.check_form(url)?;
        match url.host() {
            Some(Host::Ipv4(ip)) => self.judge(&[ip.into()]).map(|_| ()),
            Some(Host::Ipv6(ip)) => self.judge(&[ip.into()]).map(|_| ()),
            Some(Host::Domain(name)) => self.resolve(name).await.map(|_| ()),
            None => Err(Refusal::Unknown),
        }
    }

    /// One address inside a network is enough to refuse the whole name.
    fn judge(&self, ips: &[IpAddr]) -> Result<Vec<IpAddr>, Refusal> {
        if ips.is_empty() {
            return Err(Refusal::Unknown);
        }
        if ips.iter().all(|ip| self.policy.ip_allowed(*ip)) {
            Ok(ips.to_vec())
        } else {
            Err(Refusal::NotPublic)
        }
    }

    pub async fn resolve(&self, name: &str) -> Result<Vec<IpAddr>, Refusal> {
        let name = name.trim_end_matches('.').to_ascii_lowercase();
        if let Some(known) = self.names.lock().unwrap().get(&name) {
            return known.clone();
        }
        let answer = if name == "localhost" || [".localhost", ".local", ".internal"].iter().any(|s| name.ends_with(s)) {
            Err(Refusal::NotPublic)
        } else if self.policy.test_ports.is_some() && name.ends_with(".test") {
            Ok(vec![Ipv4Addr::LOCALHOST.into()])
        } else {
            let found = tokio::time::timeout(Duration::from_secs(8), tokio::net::lookup_host((name.as_str(), 443))).await;
            match found {
                Ok(Ok(addresses)) => self.judge(&addresses.map(|a| a.ip()).collect::<Vec<_>>()),
                _ => Err(Refusal::Unknown),
            }
        };
        self.names.lock().unwrap().insert(name, answer.clone());
        answer
    }

    /// An HTTP client that can only reach what this guard allows, on redirects too, and stays on the host it was sent to.
    pub fn http_client(&self, user_agent: &str) -> reqwest::Result<reqwest::Client> {
        let guard = self.clone();
        let redirects = reqwest::redirect::Policy::custom(move |attempt| {
            let literal = match attempt.url().host() {
                Some(Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
                Some(Host::Ipv6(ip)) => Some(IpAddr::V6(ip)),
                _ => None,
            };
            let leaves = attempt.previous().first().is_some_and(|first| !crate::site::Site::new(first).is_same_host(attempt.url()));
            if leaves || attempt.previous().len() > 5 {
                attempt.stop()
            } else if let Err(refusal) = guard.check_form(attempt.url()) {
                attempt.error(refusal)
            } else if literal.is_some_and(|ip| !guard.policy.ip_allowed(ip)) {
                attempt.error(Refusal::NotPublic)
            } else {
                attempt.follow()
            }
        });
        reqwest::Client::builder()
            .user_agent(user_agent)
            .no_proxy()
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(15))
            .redirect(redirects)
            .dns_resolver(Arc::new(GuardedNames(self.clone())))
            .build()
    }
}

/// Gives the HTTP client the addresses the guard judged, so that it cannot be sent anywhere else in between.
struct GuardedNames(Guard);

impl reqwest::dns::Resolve for GuardedNames {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let guard = self.0.clone();
        Box::pin(async move {
            let ips = guard.resolve(name.as_str()).await?;
            let addresses: reqwest::dns::Addrs = Box::new(ips.into_iter().map(|ip| SocketAddr::new(ip, 0)));
            Ok(addresses)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn check(url: &str) -> Result<(), Refusal> {
        Guard::new(AddressPolicy::default()).check(&Url::parse(url).unwrap()).await
    }

    #[tokio::test]
    async fn inside_addresses_are_refused_however_they_are_written() {
        for url in [
            "http://127.0.0.1/", "http://2130706433/", "http://0x7f.1/", "http://0177.0.0.1/", "http://[::1]/",
            "http://[::ffff:10.0.0.1]/", "http://10.0.0.38/", "http://100.64.0.1/", "http://169.254.169.254/latest/",
            "http://localhost/", "http://a.localhost/", "http://metadata.google.internal/", "http://printer.local/",
            "http://0.0.0.0/",
        ] {
            assert_eq!(check(url).await, Err(Refusal::NotPublic), "{url}");
        }
    }

    #[tokio::test]
    async fn only_web_addresses_on_web_ports() {
        assert_eq!(check("ftp://1.1.1.1/").await, Err(Refusal::Scheme));
        assert_eq!(check("file:///etc/passwd").await, Err(Refusal::Scheme));
        assert_eq!(check("http://1.1.1.1:8080/").await, Err(Refusal::Port));
        assert_eq!(check("https://1.1.1.1:22/").await, Err(Refusal::Port));
        assert_eq!(check("https://me:pw@1.1.1.1/").await, Err(Refusal::Credentials));
        assert_eq!(check("https://1.1.1.1/").await, Ok(()));
        assert_eq!(check("http://1.1.1.1:443/").await, Ok(()));
    }

    #[test]
    fn a_name_with_one_inside_address_is_refused() {
        let guard = Guard::new(AddressPolicy::default());
        let public: IpAddr = "93.184.216.34".parse().unwrap();
        assert!(guard.judge(&[public]).is_ok());
        assert_eq!(guard.judge(&[public, "10.0.0.1".parse().unwrap()]), Err(Refusal::NotPublic));
        assert_eq!(guard.judge(&[]), Err(Refusal::Unknown));
    }

    #[tokio::test]
    async fn the_http_client_cannot_be_led_inside() {
        let guard = Guard::new(AddressPolicy::default());
        guard.names.lock().unwrap().insert("rebind.example".into(), Err(Refusal::NotPublic));
        let client = guard.http_client("test").unwrap();
        assert!(client.get("http://rebind.example/").send().await.is_err());
    }

    #[tokio::test]
    async fn test_sites_open_no_other_port_and_no_other_name() {
        let guard = Guard::new(AddressPolicy::local_test_sites(vec![4567]));
        let check = |u: &str| {
            let (guard, url) = (guard.clone(), Url::parse(u).unwrap());
            async move { guard.check(&url).await }
        };
        assert_eq!(check("http://shop.test:4567/").await, Ok(()));
        assert_eq!(check("http://127.0.0.1:9090/").await, Err(Refusal::Port));
        assert_eq!(check("http://10.0.0.1:4567/").await, Err(Refusal::NotPublic));
    }
}
