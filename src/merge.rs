//! 条目顺序与置顶合并（feat.md §5）。
//!
//! - 用户拖拽后的完整顺序按目标 exe 全路径记录到 `order`
//! - 下次启动：已记录顺序的应用按记录排列在前，新增应用按名称排序追加在后
//! - 手动拖入的 `pinned` 条目与扫描结果按目标路径去重合并；
//!   不在 `order` 中的 pinned 条目置于网格最前（置顶语义）

use crate::model::{path_key, AppEntry, EntrySource};
use crate::pinyin_search::compare_names;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 合并扫描结果与持久化的 order/pinned，得到展示列表。
///
/// `file_exists` 注入存在性检查以便测试。
pub fn merge_entries(
    order: &[String],
    pinned: &[String],
    scanned: Vec<AppEntry>,
    file_exists: impl Fn(&Path) -> bool,
) -> Vec<AppEntry> {
    // 1. 构建条目池：扫描结果 +（去重后补入的）pinned 条目
    let mut pool: HashMap<String, AppEntry> = HashMap::new();
    for entry in scanned {
        pool.insert(entry.path_key(), entry);
    }
    for p in pinned {
        let path = PathBuf::from(p);
        let key = path_key(&path);
        if pool.contains_key(&key) {
            continue; // 与扫描结果重复
        }
        if !file_exists(&path) {
            continue; // 文件不存在
        }
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| p.clone());
        pool.insert(key, AppEntry::new(name, path, "", EntrySource::Pinned));
    }

    // 2. 按 order 记录排列在前
    let mut result: Vec<AppEntry> = Vec::new();
    for key in order {
        if let Some(entry) = pool.remove(key.as_str()) {
            result.push(entry);
        }
    }

    // 3. 不在 order 中的 pinned 条目 → 置于最前（保持 pinned 列表内的相对顺序）
    let mut pinned_front: Vec<AppEntry> = Vec::new();
    for p in pinned {
        let key = path_key(Path::new(p));
        if let Some(entry) = pool.remove(&key) {
            pinned_front.push(entry);
        }
    }
    let mut result: Vec<AppEntry> = pinned_front.into_iter().chain(result).collect();

    // 4. 剩余（新增）应用按名称排序追加在后
    let mut rest: Vec<AppEntry> = pool.into_values().collect();
    rest.sort_by(|a, b| compare_names(&a.name, &b.name));
    result.extend(rest);
    result
}

/// 把展示顺序压平成 order 列表（目标全路径小写）。
pub fn current_order(entries: &[AppEntry]) -> Vec<String> {
    entries.iter().map(|e| e.path_key()).collect()
}

/// 把一个文件加入 pinned 列表（去重、放最前，feat.md §2.5）。
pub fn pin_file(pinned: &mut Vec<String>, path: &Path) {
    let key = path_key(path);
    pinned.retain(|p| path_key(Path::new(p)) != key);
    pinned.insert(0, path.to_string_lossy().into_owned());
}

/// 把一个文件从 pinned 列表移除（右键「删除此快速打开」，按路径小写匹配）。
pub fn unpin_file(pinned: &mut Vec<String>, path: &Path) {
    let key = path_key(path);
    pinned.retain(|p| path_key(Path::new(p)) != key);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, target: &str) -> AppEntry {
        AppEntry::new(name, target, "", EntrySource::StartMenu)
    }

    #[test]
    fn order_first_new_appended_sorted() {
        let scanned = vec![entry("计算器", "c:/calc.exe"), entry("微信", "c:/wx.exe"), entry("支付宝", "c:/zfb.exe")];
        // 用户把微信排最前
        let order = vec!["c:/wx.exe".to_string()];
        let merged = merge_entries(&order, &[], scanned, |_| true);
        let names: Vec<&str> = merged.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["微信", "计算器", "支付宝"]);
    }

    #[test]
    fn new_apps_appended_after_ordered() {
        let scanned = vec![entry("B", "b:/b.exe"), entry("A", "a:/a.exe"), entry("C", "c:/c.exe")];
        let order = vec!["c:/c.exe".to_string(), "b:/b.exe".to_string()];
        let merged = merge_entries(&order, &[], scanned, |_| true);
        let names: Vec<&str> = merged.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["C", "B", "A"]);
    }

    #[test]
    fn pinned_merged_and_dedup() {
        let scanned = vec![entry("计算器", "c:/calc.exe"), entry("微信", "C:/WX.exe")];
        let order = vec!["c:/calc.exe".into()];
        // pinned 里一个是已有目标（大小写不同 → 去重合并），一个是新文件
        let pinned = vec!["c:/wx.exe".to_string(), "d:/mytool.exe".to_string()];
        let merged = merge_entries(&order, &pinned, scanned, |p| p != Path::new("c:/不存在.exe"));
        let names: Vec<&str> = merged.iter().map(|e| e.name.as_str()).collect();
        // 不在 order 中的 pinned（含与扫描去重合并的微信）放最前；order 中的次之；新增追加
        assert_eq!(names, ["微信", "mytool", "计算器"]);
        assert_eq!(merged[0].source, EntrySource::StartMenu); // 微信沿用扫描条目（名称保留）
        assert_eq!(merged[1].source, EntrySource::Pinned);
    }

    #[test]
    fn pinned_missing_file_skipped() {
        let merged = merge_entries(&[], &["z:/nope.exe".to_string()], vec![], |_| false);
        assert!(merged.is_empty());
    }

    #[test]
    fn current_order_flattens() {
        let v = vec![entry("A", "C:/A.exe"), entry("B", "c:/b.EXE")];
        assert_eq!(current_order(&v), vec!["c:/a.exe", "c:/b.exe"]);
    }

    #[test]
    fn pin_file_dedup_and_front() {
        let mut pinned = vec!["c:/a.exe".to_string(), "c:/b.exe".to_string()];
        pin_file(&mut pinned, Path::new("C:/B.exe")); // 已存在 → 移到最前并去重
        assert_eq!(pinned, vec!["C:/B.exe", "c:/a.exe"]);
        pin_file(&mut pinned, Path::new("c:/new.exe"));
        assert_eq!(pinned.len(), 3);
        assert_eq!(pinned[0], "c:/new.exe");
    }

    #[test]
    fn unpin_file_removes_case_insensitive() {
        let mut pinned = vec!["c:/a.exe".to_string(), "C:/Tools/B.exe".to_string()];
        unpin_file(&mut pinned, Path::new("c:/tools/b.exe")); // 大小写不同也能命中
        assert_eq!(pinned, vec!["c:/a.exe"]);
        unpin_file(&mut pinned, Path::new("c:/不在列表.exe"));
        assert_eq!(pinned, vec!["c:/a.exe"]); // 未命中时无影响
    }
}
