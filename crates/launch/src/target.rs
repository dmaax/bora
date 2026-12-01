//! `MinecraftTarget::parse` (minecraft/launch/MinecraftTarget.cpp).

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MinecraftTarget {
    pub address: String,
    pub port: u16,
    pub world: String,
}

impl MinecraftTarget {
    pub fn parse(full: &str, use_world: bool) -> Self {
        if use_world {
            return MinecraftTarget { world: full.to_owned(), ..Default::default() };
        }
        let mut split: Vec<String> = full.split(':').map(str::to_owned).collect();
        if full.starts_with('[')
            && let Some(bracket) = full.find(']').filter(|&b| b > 0)
        {
            let ipv6 = &full[1..bracket];
            let port = full[bracket + 1..].trim();
            split = if let Some(p) = port.strip_prefix(':').filter(|_| !ipv6.is_empty()) {
                vec![ipv6.to_owned(), p.to_owned()]
            } else {
                vec![ipv6.to_owned()]
            };
        }
        if split.len() > 2 {
            split = vec![full.to_owned()];
        }
        // QString::toUInt (whitespace tolerated), then truncated into quint16 like Prism.
        let port = split.get(1).map(|p| p.trim().parse::<u32>().map(|v| v as u16).unwrap_or(25565)).unwrap_or(25565);
        MinecraftTarget { address: split[0].clone(), port, world: String::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        assert_eq!(MinecraftTarget::parse("mc.example.invalid:25570", false), MinecraftTarget { address: "mc.example.invalid".into(), port: 25570, world: String::new() });
        assert_eq!(MinecraftTarget::parse("host", false).port, 25565);
        assert_eq!(MinecraftTarget::parse("host:notaport", false).port, 25565);
        assert_eq!(MinecraftTarget::parse("host:70000", false).port, 4464, "quint16 truncation");
        assert_eq!(MinecraftTarget::parse("[::1]:1234", false), MinecraftTarget { address: "::1".into(), port: 1234, world: String::new() });
        assert_eq!(MinecraftTarget::parse("::1", false).address, "::1");
        assert_eq!(MinecraftTarget::parse("My World", true).world, "My World");
    }
}
