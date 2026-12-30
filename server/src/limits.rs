//! Who is asking, and how often they may.

use std::{
    collections::{HashMap, hash_map::Entry},
    hash::Hash,
    net::{IpAddr, Ipv6Addr},
    sync::{Mutex, PoisonError},
    time::Instant,
};

use axum::http::{HeaderMap, HeaderName};

/// Clients remembered by one limiter. Each takes well under 100 bytes.
const CLIENTS: usize = 10_000;

/// An address range such as `192.168.0.0/16`. IPv4 is kept as mapped IPv6, so
/// there is only one kind to compare.
#[derive(Clone, Copy)]
struct Network {
    address: u128,
    bits: u32,
}

impl Network {
    fn parse(text: &str) -> Option<Self> {
        let (address, bits) = match text.split_once('/') {
            Some((address, bits)) => (address, Some(bits.parse::<u32>().ok()?)),
            None => (text, None),
        };
        let address: IpAddr = address.parse().ok()?;
        let longest = if address.is_ipv4() { 32 } else { 128 };
        let bits = bits.unwrap_or(longest);
        (bits <= longest).then(|| Self {
            address: number(address),
            bits: bits + 128 - longest,
        })
    }

    fn contains(&self, address: IpAddr) -> bool {
        let differing = self.address ^ number(address);
        differing.leading_zeros() >= self.bits
    }
}

fn number(address: IpAddr) -> u128 {
    match address {
        IpAddr::V4(address) => address.to_ipv6_mapped().to_bits(),
        IpAddr::V6(address) => address.to_bits(),
    }
}

/// The reverse proxies whose word is taken for a client's address.
pub struct Proxies {
    trusted: Vec<Network>,
    /// The header holding the client's address, if not `X-Forwarded-For`.
    header: Option<HeaderName>,
}

impl Proxies {
    pub fn parse(trusted: &str, header: Option<&str>) -> Result<Self, String> {
        let trusted = trusted
            .split(',')
            .map(str::trim)
            .filter(|network| !network.is_empty())
            .map(|network| {
                Network::parse(network).ok_or_else(|| {
                    format!(
                        "TRUSTED_PROXIES must be IP addresses or ranges such as \
                         192.168.1.5 or 172.16.0.0/12, separated by commas, but it has \"{network}\"."
                    )
                })
            })
            .collect::<Result<_, _>>()?;
        let header = header
            .map(|name| {
                name.parse()
                    .map_err(|_| "CLIENT_IP_HEADER must be the name of one header.".to_owned())
            })
            .transpose()?;
        Ok(Self { trusted, header })
    }

    fn header(&self) -> HeaderName {
        self.header
            .clone()
            .unwrap_or_else(|| HeaderName::from_static("x-forwarded-for"))
    }

    /// Whether this looks like a reverse proxy that is missing in the settings:
    /// it is close by and names a client, but isn't trusted.
    pub fn is_overlooked(&self, peer: IpAddr, headers: &HeaderMap) -> bool {
        let close = match peer.to_canonical() {
            IpAddr::V4(peer) => peer.is_private() || peer.is_loopback(),
            IpAddr::V6(peer) => peer.is_unique_local() || peer.is_loopback(),
        };
        close && !self.trusts(peer) && headers.contains_key(self.header())
    }

    fn trusts(&self, peer: IpAddr) -> bool {
        self.trusted.iter().any(|network| network.contains(peer))
    }

    /// The address to count a request under. `None` stands for a trusted proxy
    /// that didn't say whom it is asking for.
    pub fn client(&self, peer: IpAddr, headers: &HeaderMap) -> Option<IpAddr> {
        if !self.trusts(peer) {
            return Some(peer);
        }
        // A client can send this header too. The proxy adds what it saw at the
        // end, so only the last entry is worth anything.
        let last = headers
            .get_all(self.header())
            .iter()
            .next_back()?
            .to_str()
            .ok()?;
        let last = last.rsplit(',').next()?.trim();
        last.parse()
            .or_else(|_| {
                last.parse()
                    .map(|address: std::net::SocketAddr| address.ip())
            })
            .ok()
    }
}

/// One home or phone usually has a whole IPv6 /64 to pick addresses from.
pub fn client_key(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) => first_bits(address, 64),
        address => address,
    }
}

/// Some connections, and most rented servers, have a whole IPv6 /48, which is
/// 65,536 of those. IPv4 addresses are too scarce for that.
fn network_key(address: IpAddr) -> Option<IpAddr> {
    match address.to_canonical() {
        IpAddr::V6(address) => Some(first_bits(address, 48)),
        IpAddr::V4(_) => None,
    }
}

/// Whom to count a guess at a password under. It is for one account only, so
/// others on the same network hardly notice.
pub fn guesser_key(address: IpAddr) -> IpAddr {
    network_key(address).unwrap_or(address)
}

fn first_bits(address: Ipv6Addr, bits: u32) -> IpAddr {
    Ipv6Addr::from_bits(address.to_bits() >> (128 - bits) << (128 - bits)).into()
}

/// How many requests may come at once, and how fast the allowance comes back.
#[derive(Clone, Copy)]
pub struct Rate {
    pub burst: f64,
    pub per_second: f64,
}

#[derive(Clone, Copy)]
struct Bucket {
    left: f64,
    at: Instant,
}

impl Rate {
    fn left(self, bucket: Bucket, now: Instant) -> f64 {
        let passed = now.saturating_duration_since(bucket.at).as_secs_f64();
        (bucket.left + passed * self.per_second).min(self.burst)
    }

    /// Take one request, or say in how many seconds there will be one.
    fn take(self, bucket: &mut Bucket, now: Instant) -> Result<(), u64> {
        let left = self.left(*bucket, now);
        let allowed = left >= 1.0;
        *bucket = Bucket {
            left: if allowed { left - 1.0 } else { left },
            at: now,
        };
        if allowed {
            Ok(())
        } else {
            Err(((1.0 - left) / self.per_second).ceil().max(1.0) as u64)
        }
    }

    fn full(self, now: Instant) -> Bucket {
        Bucket {
            left: self.burst,
            at: now,
        }
    }
}

/// The allowances of many, of whom at most `capacity` are remembered.
pub struct Buckets<Key> {
    rate: Rate,
    capacity: usize,
    known: HashMap<Key, Bucket>,
    /// Shared by everyone there is no room to remember.
    crowd: Bucket,
}

impl<Key: Copy + Eq + Hash> Buckets<Key> {
    pub fn new(rate: Rate, capacity: usize) -> Self {
        Self {
            rate,
            capacity,
            known: HashMap::new(),
            crowd: rate.full(Instant::now()),
        }
    }

    /// Whoever has their full allowance needs no remembering.
    pub fn forget_quiet(&mut self, now: Instant) {
        self.known
            .retain(|_, bucket| self.rate.left(*bucket, now) < self.rate.burst);
    }

    fn find(&mut self, key: Key, now: Instant) -> &mut Bucket {
        if self.known.len() >= self.capacity && !self.known.contains_key(&key) {
            self.forget_quiet(now);
        }
        if self.known.len() < self.capacity || self.known.contains_key(&key) {
            self.known.entry(key).or_insert(self.rate.full(now))
        } else {
            &mut self.crowd
        }
    }

    pub fn take(&mut self, key: Key, now: Instant) -> Result<(), u64> {
        let rate = self.rate;
        rate.take(self.find(key, now), now)
    }

    /// Like `take`, but without using anything up.
    fn peek(&mut self, key: Key, now: Instant) -> Result<(), u64> {
        let rate = self.rate;
        let mut bucket = *self.find(key, now);
        rate.take(&mut bucket, now)
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.known.is_empty()
    }

    /// Undo one `take`.
    pub fn give_back(&mut self, key: Key, now: Instant) {
        let rate = self.rate;
        let bucket = self.find(key, now);
        *bucket = Bucket {
            left: (rate.left(*bucket, now) + 1.0).min(rate.burst),
            at: now,
        };
    }
}

/// Limits every client, and every IPv6 /48 they come from.
pub struct Limiter(Mutex<[Buckets<IpAddr>; 2]>);

impl Limiter {
    pub fn new(client: Rate, network: Rate) -> Self {
        Self::with_capacity(client, network, CLIENTS)
    }

    fn with_capacity(client: Rate, network: Rate, capacity: usize) -> Self {
        Self(Mutex::new(
            [client, network].map(|rate| Buckets::new(rate, capacity)),
        ))
    }

    /// Forget the addresses of clients that have been quiet for a while.
    pub fn tidy(&self, now: Instant) {
        for buckets in &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner) {
            buckets.forget_quiet(now);
        }
    }

    /// Count a request, or say how many seconds to wait before the next.
    pub fn check(&self, address: IpAddr, now: Instant) -> Result<(), u64> {
        let [clients, networks] = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // The network first, so that it can't fill the memory for clients. But
        // it is only charged for what its clients may do, so that one of them
        // can't use up what the others share.
        let network = network_key(address);
        if let Some(network) = network {
            networks.peek(network, now)?;
        }
        clients.take(client_key(address), now)?;
        network.map_or(Ok(()), |network| networks.take(network, now))
    }
}

/// One allowance for everyone together.
pub struct Shared {
    rate: Rate,
    bucket: Mutex<Bucket>,
}

impl Shared {
    pub fn new(rate: Rate) -> Self {
        Self {
            rate,
            bucket: Mutex::new(rate.full(Instant::now())),
        }
    }

    pub fn check(&self, now: Instant) -> Result<(), u64> {
        let mut bucket = self.bucket.lock().unwrap_or_else(PoisonError::into_inner);
        self.rate.take(&mut bucket, now)
    }
}

/// Counts the requests being answered at this moment. It needs no limit on
/// what it remembers, because there is one on connections.
pub struct Crowding {
    client: usize,
    network: usize,
    /// The number says how many bits of the address count.
    running: Mutex<HashMap<(u8, IpAddr), usize>>,
}

/// One request being answered.
pub struct Place<'a> {
    crowding: &'a Crowding,
    keys: [Option<(u8, IpAddr)>; 2],
}

impl Crowding {
    /// At most `client` requests at once from a client, and `network` from an
    /// IPv6 /48.
    pub fn new(client: usize, network: usize) -> Self {
        Self {
            client,
            network,
            running: Mutex::default(),
        }
    }

    /// The request counts until the place is dropped.
    pub fn enter(&self, address: IpAddr) -> Option<Place<'_>> {
        let client = (64, client_key(address));
        let network = network_key(address).map(|network| (48, network));
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        let count = |key| running.get(&key).copied().unwrap_or(0);
        if count(client) >= self.client || network.is_some_and(|key| count(key) >= self.network) {
            return None;
        }
        let keys = [Some(client), network];
        for key in keys.into_iter().flatten() {
            *running.entry(key).or_default() += 1;
        }
        Some(Place {
            crowding: self,
            keys,
        })
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let running = &self.crowding.running;
        let mut running = running.lock().unwrap_or_else(PoisonError::into_inner);
        for key in self.keys.into_iter().flatten() {
            if let Entry::Occupied(mut count) = running.entry(key) {
                *count.get_mut() -= 1;
                if *count.get() == 0 {
                    count.remove();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const PRIVATE: &str = "10.0.0.0/8, 192.168.1.5, fc00::/7";

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn forwarded(values: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append("x-forwarded-for", value.parse().unwrap());
        }
        headers
    }

    #[test]
    fn ranges_match_only_their_own_addresses() {
        let network = |text| Network::parse(text).unwrap();
        assert!(network("172.16.0.0/12").contains(ip("172.31.255.255")));
        assert!(!network("172.16.0.0/12").contains(ip("172.32.0.0")));
        assert!(network("172.16.0.0/12").contains(ip("::ffff:172.16.0.1")));
        assert!(network("192.168.1.5").contains(ip("192.168.1.5")));
        assert!(!network("192.168.1.5").contains(ip("192.168.1.4")));
        assert!(network("0.0.0.0/0").contains(ip("8.8.8.8")));
        assert!(!network("0.0.0.0/0").contains(ip("2001:db8::1")));
        assert!(network("fc00::/7").contains(ip("fd12::1")));
        assert!(!network("::1").contains(ip("127.0.0.1")));
        for wrong in [
            "",
            "proxy",
            "10.0.0.0/33",
            "::/129",
            "10.0.0.0/",
            "10.0.0/8",
        ] {
            assert!(Network::parse(wrong).is_none(), "{wrong}");
        }
    }

    #[test]
    fn only_a_trusted_proxy_can_name_the_client() {
        let proxies = Proxies::parse(PRIVATE, None).unwrap();
        let spoofed = forwarded(&["1.1.1.1", "2.2.2.2, 3.3.3.3"]);
        assert_eq!(proxies.client(ip("9.9.9.9"), &spoofed), Some(ip("9.9.9.9")));
        assert_eq!(
            proxies.client(ip("10.1.1.1"), &spoofed),
            Some(ip("3.3.3.3"))
        );
        let mapped = ip("::ffff:192.168.1.5");
        assert_eq!(proxies.client(mapped, &spoofed), Some(ip("3.3.3.3")));
        let with_port = forwarded(&["[2001:db8::1]:4711"]);
        assert_eq!(
            proxies.client(ip("10.1.1.1"), &with_port),
            Some(ip("2001:db8::1"))
        );
        // The entry before a broken one may well be the client's own invention.
        for broken in [forwarded(&[]), forwarded(&["1.1.1.1, unknown"])] {
            assert_eq!(proxies.client(ip("10.1.1.1"), &broken), None);
        }
    }

    #[test]
    fn another_header_replaces_the_usual_one() {
        let proxies = Proxies::parse(PRIVATE, Some("CF-Connecting-IP")).unwrap();
        let mut headers = forwarded(&["1.1.1.1"]);
        assert_eq!(proxies.client(ip("10.1.1.1"), &headers), None);
        headers.insert("cf-connecting-ip", "4.4.4.4".parse().unwrap());
        assert_eq!(
            proxies.client(ip("10.1.1.1"), &headers),
            Some(ip("4.4.4.4"))
        );
        assert_eq!(proxies.client(ip("9.9.9.9"), &headers), Some(ip("9.9.9.9")));
        assert!(Proxies::parse(PRIVATE, Some("two words")).is_err());
        assert!(Proxies::parse("10.0.0.0/8, nginx", None).is_err());
    }

    #[test]
    fn a_proxy_missing_in_the_settings_is_noticed() {
        let proxies = Proxies::parse("192.168.1.5", None).unwrap();
        let headers = forwarded(&["1.1.1.1"]);
        for close in ["172.16.3.1", "::ffff:192.168.1.6", "127.0.0.1", "fd00::1"] {
            assert!(proxies.is_overlooked(ip(close), &headers), "{close}");
            assert!(!proxies.is_overlooked(ip(close), &forwarded(&[])));
        }
        for other in ["192.168.1.5", "9.9.9.9", "2001:db8::1"] {
            assert!(!proxies.is_overlooked(ip(other), &headers), "{other}");
        }
    }

    const TWO: Rate = Rate {
        burst: 2.0,
        per_second: 0.1,
    };
    const PLENTY: Rate = Rate {
        burst: 1000.0,
        per_second: 1000.0,
    };

    #[test]
    fn a_client_waits_for_its_allowance_to_come_back() {
        let limiter = Limiter::new(TWO, PLENTY);
        let start = Instant::now();
        let check =
            |client, seconds| limiter.check(ip(client), start + Duration::from_secs(seconds));
        assert_eq!(check("1.1.1.1", 0), Ok(()));
        assert_eq!(check("1.1.1.1", 0), Ok(()));
        assert_eq!(check("1.1.1.1", 0), Err(10));
        assert_eq!(check("::ffff:1.1.1.1", 4), Err(6));
        assert_eq!(check("1.1.1.2", 4), Ok(()));
        assert_eq!(check("1.1.1.1", 11), Ok(()));
        assert_eq!(check("1.1.1.1", 11), Err(9));
        // One /64 counts as one client.
        assert_eq!(check("2001:db8::1", 0), Ok(()));
        assert_eq!(check("2001:db8::ffff:2", 0), Ok(()));
        assert_eq!(check("2001:db8::3", 0), Err(10));
        assert_eq!(check("2001:db8:0:1::3", 0), Ok(()));
    }

    #[test]
    fn a_network_with_many_clients_is_limited_too() {
        let network = Rate {
            burst: 5.0,
            per_second: 1.0,
        };
        let limiter = Limiter::new(TWO, network);
        let now = Instant::now();
        // One of its clients doesn't use up what the others share.
        for _ in 0..50 {
            let _ = limiter.check(ip("2001:db8:7::1"), now);
        }
        for number in 1..4 {
            let client = ip(&format!("2001:db8:7:{number}::1"));
            assert_eq!(limiter.check(client, now), Ok(()));
        }
        for number in 4..1000 {
            let client = ip(&format!("2001:db8:7:{number:x}::1"));
            assert_eq!(limiter.check(client, now), Err(1));
        }
        // Those that were refused weren't remembered either.
        assert_eq!(limiter.0.lock().unwrap()[0].known.len(), 4);
        assert_eq!(limiter.check(ip("2001:db8:8::1"), now), Ok(()));
        // IPv4 neighbours have nothing to do with each other.
        for number in 0..100 {
            let client = ip(&format!("1.1.1.{number}"));
            assert_eq!(limiter.check(client, now), Ok(()));
        }
    }

    #[test]
    fn an_allowance_for_everyone_comes_back() {
        let shared = Shared::new(TWO);
        let now = Instant::now();
        assert_eq!(shared.check(now), Ok(()));
        assert_eq!(shared.check(now), Ok(()));
        assert_eq!(shared.check(now), Err(10));
        assert_eq!(shared.check(now + Duration::from_secs(10)), Ok(()));
    }

    #[test]
    fn a_client_and_a_network_have_only_so_many_requests_at_once() {
        let crowding = Crowding::new(2, 3);
        let first = crowding.enter(ip("2001:db8::1"));
        let second = crowding.enter(ip("2001:db8::2"));
        assert!(first.is_some() && second.is_some());
        assert!(crowding.enter(ip("2001:db8::3")).is_none());
        let third = crowding.enter(ip("2001:db8:0:1::1"));
        assert!(third.is_some());
        assert!(crowding.enter(ip("2001:db8:0:2::1")).is_none());
        assert!(crowding.enter(ip("2001:db8:1::1")).is_some());
        let others = [(); 3].map(|()| crowding.enter(ip("1.1.1.1")).is_some());
        assert_eq!(others, [true; 3], "each was over before the next");
        drop(first);
        assert!(crowding.enter(ip("2001:db8:0:2::1")).is_some());
        drop((second, third));
        assert!(crowding.running.lock().unwrap().is_empty());
    }

    #[test]
    fn a_full_limiter_stays_small_and_still_limits() {
        let limiter = Limiter::with_capacity(TWO, PLENTY, 100);
        let now = Instant::now();
        let client = |number: u32| IpAddr::V4(number.into());
        for number in 0..100 {
            assert_eq!(limiter.check(client(number), now), Ok(()));
        }
        // Newcomers share one allowance, and the known ones keep theirs.
        let newcomers = (100..1000).filter(|number| limiter.check(client(*number), now).is_ok());
        assert_eq!(newcomers.count(), 2);
        assert_eq!(limiter.check(client(7), now), Ok(()));
        assert_eq!(limiter.check(client(7), now), Err(10));
        assert_eq!(limiter.0.lock().unwrap()[0].known.len(), 100);

        // Clients that have been quiet for long enough make room again.
        let later = now + Duration::from_secs(60);
        assert_eq!(limiter.check(client(5000), later), Ok(()));
        assert_eq!(limiter.0.lock().unwrap()[0].known.len(), 1);
        limiter.tidy(later);
        assert_eq!(limiter.0.lock().unwrap()[0].known.len(), 1);
        limiter.tidy(later + Duration::from_secs(60));
        assert!(limiter.0.lock().unwrap()[0].known.is_empty());
    }
}
