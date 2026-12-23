//! Chooses the host ports that containers are published on.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    time::Duration,
};

/// Published ports of a container, keyed by container port.
pub type Ports = BTreeMap<u16, u16>;

/// Ports chosen for containers that may not exist yet, by container name.
pub(crate) type Claims = HashMap<String, Ports>;

/// Whether nothing on this computer uses a port.
///
/// Binding alone does not tell: macOS lets a program take a port of one address while another
/// listens on all of them, and would then steal its connections.
pub(crate) fn is_free(port: u16) -> bool {
    let answers = |ip: IpAddr| {
        let address = SocketAddr::new(ip, port);
        TcpStream::connect_timeout(&address, Duration::from_millis(100)).is_ok()
    };
    !answers(Ipv4Addr::LOCALHOST.into())
        && !answers(Ipv6Addr::LOCALHOST.into())
        && TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
}

/// Picks a host port for every container port: the one it has in `current` if that is usable, or
/// else the first usable one counting up from the container port itself, which is the one that
/// people know.
///
/// `taken` ports are free right now, but belong to something that is not running.
pub(crate) fn choose(
    container_ports: &[u16],
    current: &Ports,
    taken: &HashSet<u16>,
    is_usable: impl Fn(u16) -> bool,
) -> Option<Ports> {
    let mut chosen = Ports::new();
    // First, so that a new port never lands on one that is about to be kept.
    for port in container_ports {
        if let Some(host) = current.get(port).filter(|p| is_usable(**p)) {
            chosen.insert(*port, *host);
        }
    }
    for port in container_ports {
        if !chosen.contains_key(port) {
            let used: HashSet<_> = chosen.values().copied().collect();
            let host = (*port..=u16::MAX)
                .find(|p| !used.contains(p) && !taken.contains(p) && is_usable(*p))?;
            chosen.insert(*port, host);
        }
    }
    Some(chosen)
}

/// The ports that an error message is about.
pub(crate) fn mentioned(message: &str, ports: &Ports) -> Vec<u16> {
    let numbers: HashSet<&str> = message.split(|c: char| !c.is_ascii_digit()).collect();
    let is_mentioned = |port: &u16| numbers.contains(port.to_string().as_str());
    ports.values().copied().filter(is_mentioned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LND: [u16; 3] = [9735, 8080, 10009];

    fn pick(current: &Ports, taken: &[u16], busy: &[u16]) -> Vec<u16> {
        let taken = taken.iter().copied().collect();
        let chosen = choose(&LND, current, &taken, |p| !busy.contains(&p)).unwrap();
        LND.map(|p| chosen[&p]).to_vec()
    }

    #[test]
    fn starts_from_the_familiar_ports() {
        assert_eq!(pick(&Ports::new(), &[], &[]), LND);
    }

    #[test]
    fn moves_past_ports_in_use_or_promised_to_others() {
        let ports = pick(&Ports::new(), &[9735, 9736], &[8080]);
        assert_eq!(ports, [9737, 8081, 10009]);
    }

    #[test]
    fn keeps_ports_until_they_are_busy() {
        let current = Ports::from([(9735, 5000), (8080, 5001), (10009, 5002)]);
        assert_eq!(pick(&current, &[], &[]), [5000, 5001, 5002]);
        assert_eq!(pick(&current, &[], &[5001]), [5000, 8080, 5002]);
    }

    #[test]
    fn never_uses_a_port_twice() {
        let near = [9735, 9736];
        let chosen = choose(&near, &Ports::new(), &HashSet::new(), |p| p != 9735).unwrap();
        assert_eq!(chosen, Ports::from([(9735, 9736), (9736, 9737)]));
        // The second one keeps its port, so the first has to go past it.
        let current = Ports::from([(9736, 9735)]);
        let chosen = choose(&near, &current, &HashSet::new(), |_| true).unwrap();
        assert_eq!(chosen, Ports::from([(9735, 9736), (9736, 9735)]));
    }

    #[test]
    fn notices_programs_on_any_address() {
        for address in ["127.0.0.1:0", "0.0.0.0:0"] {
            let listener = TcpListener::bind(address).unwrap();
            let port = listener.local_addr().unwrap().port();
            assert!(!is_free(port), "{address}");
            drop(listener);
            assert!(is_free(port), "{address}");
        }
    }

    #[test]
    fn finds_the_port_in_an_error() {
        let ports = Ports::from([(8080, 8080), (9735, 808)]);
        let message = "listen tcp4 127.0.0.1:8080: bind: address already in use";
        assert_eq!(mentioned(message, &ports), [8080]);
    }
}
