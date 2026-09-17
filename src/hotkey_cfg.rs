//! 唤起热键的配置表示（feat.md §1.1、§8）。
//!
//! 只有两种可选组合：Alt+Space（默认）与 Ctrl+Space。

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// 全局唤起热键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hotkey {
    CtrlSpace,
    AltSpace,
}

impl Default for Hotkey {
    fn default() -> Self {
        Self::AltSpace
    }
}

impl Hotkey {
    /// 配置文件中的字符串形式（feat.md §8）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CtrlSpace => "Ctrl+Space",
            Self::AltSpace => "Alt+Space",
        }
    }

    /// 设置窗口中显示的文字。
    pub fn display(self) -> &'static str {
        self.as_str()
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "Ctrl+Space" => Some(Self::CtrlSpace),
            "Alt+Space" => Some(Self::AltSpace),
            _ => None,
        }
    }

    /// 全部可选值（设置窗口单选用）。
    pub const ALL: [Hotkey; 2] = [Self::CtrlSpace, Self::AltSpace];
}

impl std::fmt::Display for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Hotkey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Hotkey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(Hotkey::parse(&s).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_roundtrip() {
        for hk in Hotkey::ALL {
            assert_eq!(Hotkey::parse(hk.as_str()), Some(hk));
        }
    }

    #[test]
    fn unknown_string_falls_back_to_default() {
        // serde 反序列化时未知字符串退化为默认值（feat.md §8 容错）
        assert_eq!(Hotkey::parse("Ctrl+Alt+Del"), None);
        let hk: Hotkey = serde_json::from_str("\"nope\"").unwrap();
        assert_eq!(hk, Hotkey::AltSpace);
    }

    #[test]
    fn serde_string_form() {
        assert_eq!(serde_json::to_string(&Hotkey::AltSpace).unwrap(), "\"Alt+Space\"");
    }
}
