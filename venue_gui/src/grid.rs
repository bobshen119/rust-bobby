//! 定场模式的选择逻辑：格子连选与下单区间换算。
//!
//! 与界面无关，全部为纯函数，便于单独测试。

use std::collections::BTreeSet;

use crate::slots::get_half_hour_slots;

/// 起始时间加半小时，作为表格最后一格的结束时间。
pub fn default_end(start: &str) -> String {
    get_half_hour_slots(start, "23:59", 0)
        .ok()
        .and_then(|s| s.first().map(|x| x.end_time.clone()))
        .unwrap_or_default()
}

/// 计算点击 `(col, row)` 之后的选择集合。
///
/// 只保留同一场地、时间连续的格子；点已选中的格子即取消；取消后若出现空洞则整体清空。
pub fn toggle_cell(cells: &BTreeSet<(usize, usize)>, col: usize, row: usize) -> BTreeSet<(usize, usize)> {
    let mut next = if cells.iter().any(|(c, _)| *c != col) { BTreeSet::new() } else { cells.clone() };
    if next.contains(&(col, row)) {
        next.remove(&(col, row));
    } else if next.is_empty() || next.iter().any(|(_, r)| *r + 1 == row || *r == row + 1) {
        next.insert((col, row));
    } else {
        // 与已有选择不相邻：改为从这一格重新开始。
        next.clear();
        next.insert((col, row));
    }
    let rows: Vec<usize> = next.iter().map(|(_, r)| *r).collect();
    if let (Some(min), Some(max)) = (rows.iter().min(), rows.iter().max())
        && max - min + 1 != rows.len()
    {
        next.clear();
    }
    next
}

/// 把选中的连续格子换算成下单区间：`(场地下标, 起始时间, 结束时间)`。
pub fn grid_range(cells: &BTreeSet<(usize, usize)>, labels: &[String]) -> Option<(usize, String, String)> {
    let col = cells.iter().next()?.0;
    let rows: Vec<usize> = cells.iter().map(|(_, r)| *r).collect();
    let min = *rows.iter().min()?;
    let max = *rows.iter().max()?;
    let start = labels.get(min)?.clone();
    // 结束时间取「最后一格的下一行」；若最后一行已是时间轴末格，就用最后一格的
    // 起始时间 + 半小时。用起始格计算会把整段压成第一个半小时。
    let end = match labels.get(max + 1) {
        Some(e) => e.clone(),
        None => default_end(labels.get(max)?),
    };
    Some((col, start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(list: &[(usize, usize)]) -> BTreeSet<(usize, usize)> {
        list.iter().copied().collect()
    }

    /// 把 `HH:MM` 列表构造为时间轴标签（定场表改由接口提供，这里用于测试）。
    fn labels(times: &[&str]) -> Vec<String> {
        times.iter().map(|t| (*t).to_string()).collect()
    }

    #[test]
    fn 同场地相邻格子可连选() {
        let c = toggle_cell(&cells(&[(1, 5)]), 1, 6);
        let c = toggle_cell(&c, 1, 4);
        assert_eq!(c, cells(&[(1, 4), (1, 5), (1, 6)]));
    }

    #[test]
    fn 再点已选中的格子取消() {
        assert_eq!(toggle_cell(&cells(&[(0, 3), (0, 4)]), 0, 4), cells(&[(0, 3)]));
        assert!(toggle_cell(&cells(&[(0, 3)]), 0, 3).is_empty());
    }

    #[test]
    fn 取消中间格会清空以保持连续() {
        assert!(toggle_cell(&cells(&[(0, 3), (0, 4), (0, 5)]), 0, 4).is_empty());
    }

    #[test]
    fn 换场地或不相邻都重新开始() {
        assert_eq!(toggle_cell(&cells(&[(0, 3), (0, 4)]), 2, 9), cells(&[(2, 9)]));
        assert_eq!(toggle_cell(&cells(&[(1, 3)]), 1, 9), cells(&[(1, 9)]));
    }

    #[test]
    fn 换算下单区间() {
        let labels = labels(&["07:00", "07:30", "08:00", "08:30"]);
        assert_eq!(
            grid_range(&cells(&[(2, 1), (2, 2)]), &labels),
            Some((2, "07:30".to_string(), "08:30".to_string()))
        );
        assert_eq!(grid_range(&BTreeSet::new(), &labels), None);
    }

    #[test]
    fn 末行区间自动补半小时() {
        let labels = labels(&["07:00", "07:30"]);
        assert_eq!(
            grid_range(&cells(&[(0, 1)]), &labels),
            Some((0, "07:30".to_string(), "08:00".to_string()))
        );
    }

    #[test]
    fn 选中到末格时按最后一格补半小时() {
        let labels = labels(&["20:00", "20:30", "21:00", "21:30"]);
        assert_eq!(
            grid_range(&cells(&[(0, 0), (0, 1), (0, 2), (0, 3)]), &labels),
            Some((0, "20:00".to_string(), "22:00".to_string()))
        );
    }
}
