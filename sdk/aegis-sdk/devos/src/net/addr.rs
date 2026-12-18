//! Address abstraction shared by the socket layer and the transport
//! protocols, so one socket table can serve IPv4 and IPv6 (dual-stack).

/// An IPv4 or IPv6 address.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum IpAddr {
    V4([u8; 4]),
    V6([u8; 16]),
}

/// AF_INET / AF_INET6 values as used on the wire (Linux numbers).
pub const AF_INET: u16 = 2;
pub const AF_INET6: u16 = 10;

impl IpAddr {
    pub const UNSPECIFIED_V4: IpAddr = IpAddr::V4([0; 4]);
    pub const UNSPECIFIED_V6: IpAddr = IpAddr::V6([0; 16]);

    pub fn family(&self) -> u16 {
        match self {
            IpAddr::V4(_) => AF_INET,
            IpAddr::V6(_) => AF_INET6,
        }
    }

    pub fn is_unspecified(&self) -> bool {
        match self {
            IpAddr::V4(a) => *a == [0; 4],
            IpAddr::V6(a) => *a == [0; 16],
        }
    }

    pub fn is_loopback(&self) -> bool {
        match self {
            IpAddr::V4(a) => a[0] == 127,
            IpAddr::V6(a) => *a == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
        }
    }

    /// IPv4-mapped IPv6 address (`::ffff:a.b.c.d`)?
    pub fn is_v4_mapped(&self) -> bool {
        match self {
            IpAddr::V6(a) => a[..10] == [0; 10] && a[10] == 0xff && a[11] == 0xff,
            IpAddr::V4(_) => false,
        }
    }

    /// The IPv4 address, either native or unmapped from `::ffff:`.
    pub fn as_v4(&self) -> Option<[u8; 4]> {
        match self {
            IpAddr::V4(a) => Some(*a),
            IpAddr::V6(a) if self.is_v4_mapped() => Some([a[12], a[13], a[14], a[15]]),
            IpAddr::V6(_) => None,
        }
    }

    pub fn as_v6(&self) -> Option<[u8; 16]> {
        match self {
            IpAddr::V6(a) => Some(*a),
            IpAddr::V4(_) => None,
        }
    }

    /// First four bytes, for the frozen 4-byte policy context fields.
    pub fn octets4(&self) -> [u8; 4] {
        match self {
            IpAddr::V4(a) => *a,
            IpAddr::V6(a) => [a[0], a[1], a[2], a[3]],
        }
    }

    /// Normalize for storage on a socket of `family`: an AF_INET6
    /// socket accepts IPv4 destinations as v4-mapped addresses
    /// (dual-stack, IPV6_V6ONLY=0), an AF_INET socket requires IPv4.
    pub fn for_family(self, family: u16) -> Option<IpAddr> {
        match (family, self) {
            (AF_INET, IpAddr::V4(a)) => Some(IpAddr::V4(a)),
            (AF_INET6, IpAddr::V6(a)) => Some(IpAddr::V6(a)),
            (AF_INET6, IpAddr::V4(a)) => {
                let mut v = [0u8; 16];
                v[10] = 0xff;
                v[11] = 0xff;
                v[12..].copy_from_slice(&a);
                Some(IpAddr::V6(v))
            }
            _ => None,
        }
    }
}

impl From<[u8; 4]> for IpAddr {
    fn from(a: [u8; 4]) -> Self {
        IpAddr::V4(a)
    }
}

impl From<[u8; 16]> for IpAddr {
    fn from(a: [u8; 16]) -> Self {
        IpAddr::V6(a)
    }
}

impl Default for IpAddr {
    fn default() -> Self {
        IpAddr::V4([0; 4])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4_mapped_roundtrip() {
        let a = IpAddr::from([192, 168, 1, 2]);
        let mapped = a.for_family(AF_INET6).unwrap();
        assert!(mapped.is_v4_mapped());
        assert_eq!(mapped.as_v4(), Some([192, 168, 1, 2]));
        assert_eq!(mapped.family(), AF_INET6);
        assert_eq!(a.for_family(AF_INET), Some(a));
        let v6 = IpAddr::V6([0xfe, 0xc0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(v6.for_family(AF_INET), None);
        assert_eq!(v6.as_v4(), None);
    }

    #[test]
    fn loopback_and_unspecified() {
        assert!(IpAddr::from([127, 0, 0, 1]).is_loopback());
        assert!(IpAddr::V6([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]).is_loopback());
        assert!(IpAddr::from([0; 4]).is_unspecified());
        assert!(IpAddr::V6([0; 16]).is_unspecified());
    }
}
