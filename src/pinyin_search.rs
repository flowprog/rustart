//! 拼音检索与结果排序（feat.md §3）。
//!
//! - 中文名支持无声调全拼与首字母检索；多音字展开所有读音组合（上限 32 防爆炸）。
//! - 中英混排名称保留拉丁字符参与匹配；关键字中的空格被忽略。
//! - 跳字（非连续子序列）不匹配。
//! - 名称本地化排序（中文按拼音序）。

use pinyin::{ToPinyin, ToPinyinMulti};

/// 多音字组合数上限（feat.md §3.2）
const MAX_VARIANTS: usize = 32;

/// 一个条目名对应的拼音索引：若干 (全拼, 首字母) 变体。
#[derive(Clone, Debug, Default)]
pub struct PinyinIndex {
    pub variants: Vec<(String, String)>,
}

impl PinyinIndex {
    pub fn build(name: &str) -> Self {
        Self {
            variants: pinyin_variants(name),
        }
    }
}

/// 生成名称的（全拼, 首字母）变体集合。
///
/// - 汉字：展开多音字组合（去重，截断到 MAX_VARIANTS）
/// - ASCII 字母数字：原样保留（小写化），首字母等于字符本身
/// - 其他字符（空格、标点、非 ASCII 非汉字）：忽略（feat.md §3.2 空格忽略）
pub fn pinyin_variants(name: &str) -> Vec<(String, String)> {
    let mut acc: Vec<(String, String)> = vec![(String::new(), String::new())];
    for ch in name.chars() {
        let mut char_variants: Vec<(String, String)> = Vec::new();
        if ch.is_ascii_alphanumeric() {
            let lower = ch.to_ascii_lowercase();
            char_variants.push((lower.to_string(), lower.to_string()));
        } else if let Some(multi) = ch.to_pinyin_multi() {
            for py in multi {
                let full = py.plain().to_string();
                let head = py.first_letter().to_string();
                if !char_variants.iter().any(|(f, _)| *f == full) {
                    char_variants.push((full, head));
                }
            }
        }
        // 空格/标点/其他：跳过（什么都不追加）
        if char_variants.is_empty() {
            continue;
        }
        let mut next = Vec::with_capacity(acc.len() * char_variants.len());
        'outer: for (f, i) in acc {
            for (cf, ci) in &char_variants {
                next.push((format!("{}{}", f, cf), format!("{}{}", i, ci)));
                if next.len() >= MAX_VARIANTS {
                    break 'outer;
                }
            }
        }
        acc = next;
    }
    // 去重
    let mut seen = std::collections::HashSet::new();
    acc.retain(|(f, i)| seen.insert((f.clone(), i.clone())));
    acc
}

/// 归一化搜索关键字：小写 + 去掉所有空白（feat.md §3.2）
pub fn normalize_keyword(kw: &str) -> String {
    kw.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase()
}

/// 匹配强度（feat.md §3.3），数值越大越强；None 表示不匹配。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchScore {
    /// 全拼/首字母串内部包含关键字
    PinyinSubstring = 1,
    /// 名称/exe 名包含关键字；或全拼/首字母串以关键字开头
    Contains = 2,
    /// 名称以关键字开头
    NamePrefix = 3,
}

/// 计算一个条目对关键字的匹配强度。
///
/// `name_lower`/`exe_lower` 为小写化的显示名与 exe 名（去扩展名）。
pub fn match_score(
    name_lower: &str,
    exe_lower: &str,
    index: &PinyinIndex,
    kw: &str,
) -> Option<MatchScore> {
    if kw.is_empty() {
        // 空关键字不过滤，交给上层
        return Some(MatchScore::NamePrefix);
    }
    if name_lower.starts_with(kw) {
        return Some(MatchScore::NamePrefix);
    }
    if name_lower.contains(kw) || exe_lower.contains(kw) {
        return Some(MatchScore::Contains);
    }
    for (full, initials) in &index.variants {
        if full.starts_with(kw) || initials.starts_with(kw) {
            return Some(MatchScore::Contains);
        }
    }
    for (full, initials) in &index.variants {
        if full.contains(kw) || initials.contains(kw) {
            return Some(MatchScore::PinyinSubstring);
        }
    }
    None
}

/// 名称本地化排序键：汉字取第一个读音的全拼，拉丁字符小写原样。
/// 排序时先按此键，再按原字符串兜底。
pub fn name_sort_key(name: &str) -> String {
    let mut key = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            key.push(ch.to_ascii_lowercase());
        } else if let Some(py) = ch.to_pinyin() {
            key.push_str(py.plain());
        } else {
            key.push(ch);
        }
    }
    key
}

/// 比较两个名称的本地化顺序（中文按拼音序）。
pub fn compare_names(a: &str, b: &str) -> std::cmp::Ordering {
    name_sort_key(a)
        .cmp(&name_sort_key(b))
        .then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score_for(name: &str, exe: &str, kw: &str) -> Option<MatchScore> {
        let idx = PinyinIndex::build(name);
        match_score(&name.to_lowercase(), &exe.to_lowercase(), &idx, &normalize_keyword(kw))
    }

    #[test]
    fn basic_full_and_initials() {
        // weixin / wx → 微信
        assert_eq!(score_for("微信", "weixin", "weixin"), Some(MatchScore::Contains));
        assert_eq!(score_for("微信", "weixin", "wx"), Some(MatchScore::Contains));
        // jisuanqi / jsq → 计算器
        assert_eq!(score_for("计算器", "calc", "jisuanqi"), Some(MatchScore::Contains));
        assert_eq!(score_for("计算器", "calc", "jsq"), Some(MatchScore::Contains));
    }

    #[test]
    fn polyphone_expansion() {
        // 重 = zhong/chong，任一组合命中即命中
        let vars = pinyin_variants("重");
        assert!(vars.iter().any(|(f, _)| f == "zhong"));
        assert!(vars.iter().any(|(f, _)| f == "chong"));
        assert_eq!(score_for("重装工具", "zztool", "chongzhuang"), Some(MatchScore::Contains));
        assert_eq!(score_for("重装工具", "zztool", "zhongzhuang"), Some(MatchScore::Contains));
        // 乐 = le/yue
        let vars = pinyin_variants("乐");
        assert!(vars.iter().any(|(f, _)| f == "yue"));
    }

    #[test]
    fn mixed_latin_and_space_ignore() {
        // QQ音乐：qqyinyue / qqyy
        assert_eq!(score_for("QQ音乐", "qqmusic", "qqyinyue"), Some(MatchScore::Contains));
        assert_eq!(score_for("QQ音乐", "qqmusic", "qqyy"), Some(MatchScore::Contains));
        // 关键字中的空格被忽略
        assert_eq!(score_for("QQ音乐", "qqmusic", "qq yinyue"), Some(MatchScore::Contains));
    }

    #[test]
    fn no_skip_char_match() {
        // 跳字不匹配：少了 yun 的 wangyiyinyue 不命中「网易云音乐」
        assert_eq!(score_for("网易云音乐", "netease", "wangyiyinyue"), None);
        // 正确的全拼命中
        assert_eq!(score_for("网易云音乐", "netease", "wangyiyunyinyue"), Some(MatchScore::Contains));
        // 正确的首字母命中
        assert_eq!(score_for("网易云音乐", "netease", "wyy"), Some(MatchScore::Contains));
    }

    #[test]
    fn ranking_levels() {
        // 前缀 > 包含 > 拼音子串
        assert_eq!(score_for("jsq工具", "a", "jsq"), Some(MatchScore::NamePrefix));
        assert_eq!(score_for("我的jsq", "a", "jsq"), Some(MatchScore::Contains));
        assert_eq!(score_for("计算器", "a", "jsq"), Some(MatchScore::Contains));
        // 急速前进首字母 jsqj 以 jsq 开头 → 中（Contains）
        assert_eq!(score_for("急速前进", "a", "jsq"), Some(MatchScore::Contains));
        // sqj 只在首字母串内部 → 低（PinyinSubstring）
        assert_eq!(score_for("急速前进", "a", "sqj"), Some(MatchScore::PinyinSubstring));
    }

    #[test]
    fn exe_name_matching() {
        assert_eq!(score_for("微信", "wechat", "wechat"), Some(MatchScore::Contains));
    }

    #[test]
    fn variants_cap_and_dedup() {
        // 全同音字符只会产生一个变体（去重生效）
        let vars = pinyin_variants("一一一一一一");
        assert_eq!(vars.len(), 1);
        // 大量多音字被截断到上限
        let vars = pinyin_variants("长长长长长长重重重重");
        assert!(vars.len() <= MAX_VARIANTS);
        assert!(vars.len() > 1);
    }

    #[test]
    fn localized_name_sort() {
        // 中文按拼音序：计算器(jisuanqi) < 网易云(wang...) < 微信(weixin) < 支付宝(zhifubao)
        let mut names = ["微信", "支付宝", "计算器", "网易云音乐"];
        names.sort_by(|a, b| compare_names(a, b));
        assert_eq!(names, ["计算器", "网易云音乐", "微信", "支付宝"]);
        // 数字与字母
        let mut names2 = ["Snipaste", "7-Zip", "alist"];
        names2.sort_by(|a, b| compare_names(a, b));
        assert_eq!(names2, ["7-Zip", "alist", "Snipaste"]);
    }

    #[test]
    fn keyword_normalization() {
        assert_eq!(normalize_keyword("  QQ  YinYue "), "qqyinyue");
        assert_eq!(normalize_keyword("WX"), "wx");
    }
}
