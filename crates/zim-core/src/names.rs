//! Deterministic person-name candidate generation (no LLM).
//!
//! Chinese names use a curated surname table (including compound surnames),
//! dictionary character frequencies and a name-character preference list.
//! Common foreign/Arabic names have a small fixed transliteration table, plus
//! a light syllable-based transliteration fallback.

use crate::dict::Dictionary;
use crate::engine::{Candidate, MatchQuality};
use std::collections::HashMap;

/// Common single-character surnames in rough frequency order.
const SURNAMES: &[(&str, &str)] = &[
    ("wang", "王"), ("li", "李"), ("zhang", "张"), ("liu", "刘"), ("chen", "陈"),
    ("yang", "杨"), ("huang", "黄"), ("zhao", "赵"), ("wu", "吴"), ("zhou", "周"),
    ("xu", "徐"), ("sun", "孙"), ("hu", "胡"), ("zhu", "朱"), ("gao", "高"),
    ("lin", "林"), ("he", "何"), ("guo", "郭"), ("ma", "马"), ("luo", "罗"),
    ("liang", "梁"), ("song", "宋"), ("zheng", "郑"), ("xie", "谢"), ("han", "韩"),
    ("tang", "唐"), ("feng", "冯"), ("yu", "于"), ("dong", "董"), ("xiao", "萧"),
    ("cheng", "程"), ("cao", "曹"), ("yuan", "袁"), ("deng", "邓"), ("xu", "许"),
    ("fu", "傅"), ("shen", "沈"), ("zeng", "曾"), ("peng", "彭"), ("lv", "吕"),
    ("su", "苏"), ("lu", "卢"), ("jiang", "蒋"), ("cai", "蔡"), ("jia", "贾"),
    ("ding", "丁"), ("wei", "魏"), ("xue", "薛"), ("ye", "叶"), ("yan", "阎"),
    ("yu", "余"), ("pan", "潘"), ("du", "杜"), ("dai", "戴"), ("xia", "夏"),
    ("zhong", "钟"), ("wang", "汪"), ("tian", "田"), ("ren", "任"), ("jiang", "姜"),
    ("fan", "范"), ("fang", "方"), ("shi", "石"), ("yao", "姚"), ("tan", "谭"),
    ("liao", "廖"), ("zou", "邹"), ("xiong", "熊"), ("jin", "金"), ("lu", "陆"),
    ("hao", "郝"), ("kong", "孔"), ("bai", "白"), ("cui", "崔"), ("kang", "康"),
    ("mao", "毛"), ("qiu", "邱"), ("qin", "秦"), ("jiang", "江"), ("shi", "史"),
    ("gu", "顾"), ("hou", "侯"), ("shao", "邵"), ("meng", "孟"), ("long", "龙"),
    ("wan", "万"), ("duan", "段"), ("lei", "雷"), ("qian", "钱"), ("yin", "尹"),
    ("yi", "易"), ("chang", "常"), ("wu", "武"), ("qiao", "乔"), ("he", "贺"),
    ("lai", "赖"), ("gong", "龚"), ("wen", "文"), ("dou", "窦"), ("liu", "柳"),
    ("shi", "施"), ("hua", "华"), ("tao", "陶"), ("qi", "戚"), ("li", "黎"),
    ("zhu", "祝"), ("zhuo", "卓"), ("an", "安"), ("hua", "花"), ("fang", "房"),
    ("miao", "苗"), ("feng", "凤"), ("niu", "牛"), ("guan", "关"), ("ge", "葛"),
    ("wei", "韦"), ("ni", "倪"), ("teng", "滕"), ("lei", "雷"), ("qu", "曲"),
    ("fu", "符"), ("liu", "刘"), ("zhai", "翟"), ("yin", "殷"), ("zhan", "詹"),
    ("shen", "申"), ("ran", "冉"), ("bao", "鲍"), ("lu", "鲁"), ("tan", "覃"),
];

/// Compound surnames keyed by concatenated pinyin.
const COMPOUND_SURNAMES: &[(&str, &str, f64)] = &[
    ("zhuge", "诸葛", 1900.0), ("ouyang", "欧阳", 1850.0), ("shangguan", "上官", 1600.0),
    ("sima", "司马", 1550.0), ("dongfang", "东方", 1450.0), ("huangfu", "皇甫", 1300.0),
    ("yuchi", "尉迟", 1250.0), ("gongsun", "公孙", 1200.0), ("murong", "慕容", 1150.0),
    ("linghu", "令狐", 1100.0), ("yuwen", "宇文", 1080.0), ("zhangsun", "长孙", 1020.0),
    ("situ", "司徒", 1000.0), ("sikong", "司空", 960.0), ("xiahou", "夏侯", 950.0),
    ("xuanyuan", "轩辕", 900.0), ("duanmu", "端木", 820.0), ("baili", "百里", 780.0),
    ("huyan", "呼延", 720.0), ("dongguo", "东郭", 680.0), ("nangong", "南宫", 660.0),
    ("dugu", "独孤", 650.0), ("xianyu", "鲜于", 620.0), ("lüqiu", "闾丘", 560.0),
    ("yangshe", "羊舌", 520.0), ("weisheng", "微生", 500.0), ("liangqiu", "梁丘", 470.0),
    ("yuezheng", "乐正", 440.0), ("rangsi", "壤驷", 400.0), ("gongliang", "公良", 390.0),
    ("tuoba", "拓跋", 380.0), ("jiagu", "夹谷", 360.0), ("zaifu", "宰父", 350.0),
    ("guliang", "谷梁", 340.0), ("duangan", "段干", 330.0), ("ximen", "西门", 320.0),
    ("dongmen", "东门", 300.0), ("zuoqiu", "左丘", 280.0), ("zongzheng", "宗政", 260.0),
];

/// Common given-name characters. Higher bonus means more name-like.
fn name_bonus(ch: char) -> f64 {
    match ch {
        '文' => 3.6,
        '锋' | '浩' | '翠' | '萍' => 3.3,
        '杰' | '德' | '亮' | '秀' | '英' => 3.1,
        '武' | '周' | '建' => 2.9,
        _ => {
            const COMMON_NAME_CHARS: &str = "伟芳娜敏静丽强磊军洋勇艳娟涛明超霞平刚华玉兰春梅海燕玲珍凤洁琳雪婷欣怡佳嘉宇轩然涵诺豪睿泽铭俊凯博思远志国庆安和荣昌盛兴旺福宝金龙虎鹏飞航帆成功立新民生活健康乐天阳光辉耀宗贤良才智慧琴棋书画诗词梦雨晴月星辰逸晨瑞祥吉顺达通高升峰枫丰彤妍姿婉媛娴雅韵琪瑶珊莉莎薇蕾蕊露霜冰清澈朗坤旭昊晗曦哲彦彬毅恒信义礼仁孝忠勇猛威震霆宏业泰盈满越群众邦宁靖言若溪澜汐沐霖沛润松柏竹菊莲荷";
            if COMMON_NAME_CHARS.contains(ch) {
                2.2
            } else {
                0.0
            }
        }
    }
}

/// Common foreign / Arabic names keyed by concatenated pinyin.
const FOREIGN_NAMES: &[(&str, &str)] = &[
    ("maikeer", "迈克尔"), ("yuehan", "约翰"), ("mali", "玛丽"), ("muhanmode", "穆罕默德"),
    ("aihamaide", "艾哈迈德"), ("ali", "阿里"), ("abudula", "阿卜杜拉"), ("dawei", "大卫"),
    ("tangmu", "汤姆"), ("jieke", "杰克"), ("zhanmusi", "詹姆斯"), ("weilian", "威廉"),
    ("chaersi", "查尔斯"), ("qiaozhi", "乔治"), ("yilishabai", "伊丽莎白"),
    ("yalishanda", "亚历山大"), ("bide", "彼得"), ("baoluo", "保罗"), ("luyi", "路易"),
    ("anna", "安娜"), ("suofeiya", "索菲亚"), ("fadima", "法蒂玛"), ("ayisha", "阿依莎"),
    ("yousufu", "优素福"), ("yibulaxin", "易卜拉欣"), ("haximu", "哈希姆"),
    ("alifadima", "阿里·法蒂玛"), ("musa", "穆萨"), ("yisimayi", "伊斯梅尔"),
    ("hans", "汉斯"), ("luisa", "路易莎"), ("makesi", "马克思"), ("en'gesi", "恩格斯"),
];

/// Syllables and preferred transliteration characters for foreign names.
const TRANSLIT: &[(&str, &[char])] = &[
    ("mai", &['迈', '麦']), ("ke", &['克', '科']), ("er", &['尔', '耳']),
    ("yue", &['约', '悦']), ("han", &['翰', '汉']), ("mu", &['穆', '木']),
    ("mo", &['默', '莫']), ("ha", &['哈']), ("de", &['德']), ("ai", &['艾', '埃']),
    ("li", &['里', '丽', '利']), ("a", &['阿']), ("bu", &['卜', '布']),
    ("du", &['杜', '度']), ("la", &['拉']), ("fa", &['法']), ("di", &['蒂', '迪']),
    ("ma", &['玛', '马']), ("sa", &['萨', '莎']), ("na", &['娜', '纳']),
    ("ya", &['亚', '雅']), ("si", &['斯']), ("te", &['特']), ("lin", &['林']),
    ("ken", &['肯']), ("ni", &['尼']), ("xi", &['西']), ("yi", &['伊', '易']),
    ("sha", &['莎', '沙']), ("bai", &['白', '拜']), ("an", &['安']), ("suo", &['索']),
    ("fei", &['菲', '费']), ("qiao", &['乔']), ("zhi", &['治', '志']),
    ("zhan", &['詹']), ("wei", &['威', '维']), ("cha", &['查']), ("bi", &['比']),
    ("bao", &['保', '鲍']), ("luo", &['罗']), ("lu", &['路', '露']), ("shan", &['山', '珊']),
    ("da", &['达']), ("you", &['优', '尤']), ("su", &['素', '苏']), ("fu", &['福', '夫']),
    ("xin", &['欣', '辛']), ("ti", &['提']), ("yin", &['因', '茵']), ("du", &['杜']),
];

fn surname_candidates(chunks: &[String]) -> Vec<(String, f64, usize)> {
    let mut out = Vec::new();
    if chunks.is_empty() {
        return out;
    }
    for (idx, (py, chars)) in SURNAMES.iter().enumerate() {
        if *py == chunks[0] {
            let base = 3000.0 - idx as f64 * 12.0;
            for (n, ch) in chars.chars().enumerate() {
                out.push((ch.to_string(), (base - n as f64 * 30.0).max(100.0), 1));
            }
        }
    }
    if chunks.len() >= 3 {
        let key = format!("{}{}", chunks[0], chunks[1]);
        for (py, chars, weight) in COMPOUND_SURNAMES {
            if *py == key {
                out.push(((*chars).to_string(), *weight, 2));
            }
        }
    }
    out
}

fn given_options(syllable: &str, dict: &Dictionary) -> Vec<(char, f64)> {
    let mut options: Vec<(char, f64)> = dict
        .single_chars_for_syllable(syllable)
        .into_iter()
        .filter_map(|(text, weight)| {
            let ch = text.chars().next()?;
            let bonus = name_bonus(ch);
            let base = ((weight as f64) + 1.0).ln();
            // Name-like characters get a strong boost; other characters still
            // participate with a small score so uncommon given names work too.
            let score = base + bonus + if bonus > 0.0 { 2.0 } else { 0.0 };
            Some((ch, score))
        })
        .collect();
    options.sort_by(|a, b| b.1.total_cmp(&a.1));
    options.truncate(10);
    options
}

pub(crate) fn generate(
    letters: &str,
    chunks: &[String],
    dict: &Dictionary,
    limit: usize,
) -> Vec<Candidate> {
    if limit == 0 || chunks.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(String, f64, usize)> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let pinyin = chunks.join("'");

    let push = |text: String, score: f64, order: usize,
                    scored: &mut Vec<(String, f64, usize)>,
                    seen: &mut HashMap<String, usize>| {
        if text.is_empty() {
            return;
        }
        if let Some(&existing) = seen.get(&text) {
            if score > scored[existing].1 {
                scored[existing].1 = score;
                scored[existing].2 = order;
            }
            return;
        }
        seen.insert(text.clone(), scored.len());
        scored.push((text, score, order));
    };

    // 1. Curated foreign / Arabic names.
    for (order, (py, name)) in FOREIGN_NAMES.iter().enumerate() {
        if *py == letters {
            push((*name).to_string(), 30.0 - order as f64 * 0.01, order, &mut scored, &mut seen);
        }
    }

    // 2. Chinese names: single surname + 1-2 given characters.
    let single_given = if chunks.len() >= 2 && chunks.len() <= 3 {
        let opts: Vec<Vec<(char, f64)>> =
            chunks[1..].iter().map(|s| given_options(s, dict)).collect();
        if opts.iter().all(|o| !o.is_empty()) {
            Some(opts)
        } else {
            None
        }
    } else {
        None
    };
    if let Some(given_opts) = &single_given {
        let surnames = surname_candidates(chunks);
        for (surname, surname_weight, used) in surnames.into_iter().filter(|s| s.2 == 1) {
            let _ = used;
            let mut combos: Vec<(String, f64)> = given_opts
                .first()
                .map(|first| {
                    first
                        .iter()
                        .map(|(ch, score)| (ch.to_string(), *score))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(second) = given_opts.get(1) {
                let mut next = Vec::new();
                for (prefix, prefix_score) in &combos {
                    for (ch, score) in second {
                        next.push((format!("{prefix}{ch}"), prefix_score + score));
                    }
                }
                combos = next;
            }
            let base = (surname_weight + 1.0).ln();
            for (given, given_score) in combos {
                let text = format!("{surname}{given}");
                let score = base + given_score;
                push(text, score, 1000, &mut scored, &mut seen);
            }
        }
    }

    // 3. Compound surname + 1-2 given characters.
    if chunks.len() >= 3 && chunks.len() <= 4 {
        let key = format!("{}{}", chunks[0], chunks[1]);
        if let Some((_, compound, weight)) = COMPOUND_SURNAMES.iter().find(|(py, _, _)| *py == key) {
            let given_opts: Vec<Vec<(char, f64)>> =
                chunks[2..].iter().map(|s| given_options(s, dict)).collect();
            if given_opts.iter().all(|o| !o.is_empty()) {
                let mut combos: Vec<(String, f64)> = given_opts[0]
                    .iter()
                    .map(|(ch, score)| (ch.to_string(), *score))
                    .collect();
                if let Some(second) = given_opts.get(1) {
                    let mut next = Vec::new();
                    for (prefix, prefix_score) in &combos {
                        for (ch, score) in second {
                            next.push((format!("{prefix}{ch}"), prefix_score + score));
                        }
                    }
                    combos = next;
                }
                // A valid compound surname (诸葛/欧阳/司马...) is much more
                // informative than a random single-surname 3-character split,
                // so rank those names with a clear bonus.
                let base = (weight + 1.0).ln() + 6.0;
                for (given, given_score) in combos {
                    push(
                        format!("{compound}{given}"),
                        base + given_score,
                        900,
                        &mut scored,
                        &mut seen,
                    );
                }
            }
        }
    }

    // 4. Lightweight transliteration fallback for multi-syllable foreign names.
    if (2..=5).contains(&chunks.len()) {
        let mut pools: Vec<Vec<char>> = Vec::new();
        let mut complete = true;
        for syl in chunks {
            if let Some((_, chars)) = TRANSLIT.iter().find(|(py, _)| *py == syl) {
                pools.push(chars.iter().take(2).copied().collect());
            } else {
                complete = false;
                break;
            }
        }
        if complete {
            let mut combos: Vec<(String, f64)> = pools[0]
                .iter()
                .map(|ch| (ch.to_string(), 0.0))
                .collect();
            for pool in pools.iter().skip(1) {
                let mut next = Vec::new();
                for (prefix, score) in &combos {
                    for ch in pool {
                        next.push((format!("{prefix}{ch}"), score - 0.05));
                    }
                }
                combos = next;
                if combos.len() > 24 {
                    combos.truncate(24);
                }
            }
            for (idx, (text, extra)) in combos.into_iter().enumerate() {
                push(text, 9.0 - idx as f64 * 0.02 + extra, 2000, &mut scored, &mut seen);
            }
        }
    }

    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.2.cmp(&b.2)));
    scored.truncate(limit);
    scored
        .into_iter()
        .enumerate()
        .map(|(rank, (text, score, _))| Candidate {
            text,
            pinyin: pinyin.clone(),
            weight: (score.exp().clamp(1.0, 1.0e9)) as u64,
            log_prior: (score * 10_000.0) as i64,
            quality: MatchQuality::Exact,
            score: (limit - rank) as u64,
            learned: false,
            remaining: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surname_table_has_common_and_compound_names() {
        let single: std::collections::HashSet<&str> = SURNAMES.iter().map(|(p, _)| *p).collect();
        for py in ["liang", "zhang", "zhou", "liu", "dou", "wang", "chen", "zhu"] {
            assert!(single.contains(py), "missing surname pinyin {py}");
        }
        assert!(COMPOUND_SURNAMES.iter().any(|(py, chars, _)| *py == "zhuge" && *chars == "诸葛"));
    }
}
