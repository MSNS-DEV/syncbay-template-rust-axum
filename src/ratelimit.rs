//! In-memory per-IP rate limiting (GCRA via `governor`).

use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroU32;
use std::time::Duration;

use axum::http::HeaderMap;
use governor::clock::{Clock, DefaultClock};
use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter};

/// Password attempts and deletes allowed per client IP per minute.
pub const SENSITIVE_PER_MINUTE: u32 = 30;

pub struct Limiters {
    create: DefaultKeyedRateLimiter<IpAddr>,
    sensitive: DefaultKeyedRateLimiter<IpAddr>,
}

impl Limiters {
    pub fn new(create_per_minute: u32) -> Self {
        Limiters {
            create: RateLimiter::keyed(per_minute(create_per_minute)),
            sensitive: RateLimiter::keyed(per_minute(SENSITIVE_PER_MINUTE)),
        }
    }

    /// `Err(retry_after)` when `ip` is over the paste-creation limit.
    pub fn check_create(&self, ip: IpAddr) -> Result<(), Duration> {
        check(&self.create, ip)
    }

    /// `Err(retry_after)` when `ip` is over the password-attempt / delete limit.
    pub fn check_sensitive(&self, ip: IpAddr) -> Result<(), Duration> {
        check(&self.sensitive, ip)
    }

    /// Forgets keys whose quota has fully replenished, so memory does not grow with every IP seen.
    pub fn prune(&self) {
        for l in [&self.create, &self.sensitive] {
            l.retain_recent();
            l.shrink_to_fit();
        }
    }

    pub fn tracked_keys(&self) -> usize {
        self.create.len() + self.sensitive.len()
    }
}

fn per_minute(n: u32) -> Quota {
    Quota::per_minute(NonZeroU32::new(n.max(1)).expect("non-zero"))
}

fn check(l: &DefaultKeyedRateLimiter<IpAddr>, ip: IpAddr) -> Result<(), Duration> {
    l.check_key(&ip)
        .map_err(|not_until| not_until.wait_time_from(DefaultClock::default().now()))
}

/// The client IP: the last address in `proxy_header` when configured and parseable, else the
/// TCP peer. IPv4-mapped IPv6 addresses are folded to IPv4 so one client has one key.
///
/// For a list header such as X-Forwarded-For the right-most entry is the one the nearest proxy
/// appended; earlier entries are whatever the client sent, so taking the first would let anyone
/// pick a fresh rate-limit key per request. Single-value headers (CF-Connecting-IP) are unaffected.
pub fn client_ip(headers: &HeaderMap, peer: SocketAddr, proxy_header: Option<&str>) -> IpAddr {
    let from_header = proxy_header
        .and_then(|h| headers.get(h))
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .and_then(|v| v.trim().parse::<IpAddr>().ok());
    let ip = from_header.unwrap_or(peer.ip());
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn create_limit_is_per_ip() {
        let l = Limiters::new(3);
        let a: IpAddr = "10.0.0.1".parse().unwrap();
        let b: IpAddr = "10.0.0.2".parse().unwrap();
        for _ in 0..3 {
            assert!(l.check_create(a).is_ok());
        }
        let wait = l.check_create(a).unwrap_err();
        assert!(
            wait > Duration::ZERO && wait <= Duration::from_secs(20),
            "{wait:?}"
        );
        assert!(l.check_create(b).is_ok());
        // The two limiters are independent.
        assert!(l.check_sensitive(a).is_ok());
        assert_eq!(l.tracked_keys(), 3);
    }

    #[test]
    fn client_ip_from_peer_and_proxy_header() {
        let peer: SocketAddr = "192.0.2.7:5555".parse().unwrap();
        let mut h = HeaderMap::new();
        assert_eq!(client_ip(&h, peer, None).to_string(), "192.0.2.7");
        h.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.9"));
        assert_eq!(client_ip(&h, peer, None).to_string(), "192.0.2.7");
        assert_eq!(
            client_ip(&h, peer, Some("cf-connecting-ip")).to_string(),
            "203.0.113.9"
        );
        // X-Forwarded-For: the client-written first hop is ignored, the appended one is used.
        h.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.2.3.4, 203.0.113.10"),
        );
        assert_eq!(
            client_ip(&h, peer, Some("x-forwarded-for")).to_string(),
            "203.0.113.10"
        );
        h.insert("cf-connecting-ip", HeaderValue::from_static("garbage"));
        assert_eq!(
            client_ip(&h, peer, Some("cf-connecting-ip")).to_string(),
            "192.0.2.7"
        );
        let mapped: SocketAddr = "[::ffff:198.51.100.4]:80".parse().unwrap();
        assert_eq!(client_ip(&h, mapped, None).to_string(), "198.51.100.4");
    }
}
