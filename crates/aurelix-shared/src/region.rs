const RULES: &[(&[&str], &str)] = &[
    (&["香港", "hong kong", "hongkong"], "HK"),
    (
        &[
            "台湾", "台灣", "台北", "高雄", "新北", "桃園", "台中", "taiwan", "taipei",
        ],
        "TW",
    ),
    (&["澳门", "澳門", "macau", "macao"], "MO"),
    (
        &[
            "日本",
            "东京",
            "東京",
            "大阪",
            "名古屋",
            "福冈",
            "福岡",
            "札幌",
            "京都",
            "冲绳",
            "japan",
            "tokyo",
            "osaka",
        ],
        "JP",
    ),
    (&["新加坡", "狮城", "獅城", "星洲", "singapore"], "SG"),
    (
        &[
            "韩国", "韓國", "首尔", "首爾", "釜山", "春川", "korea", "seoul",
        ],
        "KR",
    ),
    (
        &[
            "澳大利亚",
            "澳大利亞",
            "澳洲",
            "悉尼",
            "墨尔本",
            "布里斯班",
            "珀斯",
            "australia",
            "sydney",
            "melbourne",
        ],
        "AU",
    ),
    (
        &["新西兰", "新西蘭", "奥克兰", "new zealand", "auckland"],
        "NZ",
    ),
    (
        &[
            "美国",
            "美國",
            "洛杉矶",
            "洛杉磯",
            "圣何塞",
            "聖何塞",
            "西雅图",
            "西雅圖",
            "纽约",
            "紐約",
            "硅谷",
            "达拉斯",
            "達拉斯",
            "凤凰城",
            "芝加哥",
            "迈阿密",
            "亚特兰大",
            "阿什本",
            "俄勒冈",
            "华盛顿",
            "united states",
            "america",
            "los angeles",
            "san jose",
            "seattle",
            "new york",
            "dallas",
            "chicago",
            "miami",
            "silicon valley",
            "ashburn",
            "phoenix",
            "oregon",
            "usa",
        ],
        "US",
    ),
    (
        &[
            "英国",
            "英國",
            "伦敦",
            "倫敦",
            "曼彻斯特",
            "united kingdom",
            "britain",
            "england",
            "london",
        ],
        "GB",
    ),
    (
        &[
            "德国",
            "德國",
            "法兰克福",
            "法蘭克福",
            "柏林",
            "慕尼黑",
            "germany",
            "frankfurt",
            "berlin",
        ],
        "DE",
    ),
    (&["法国", "法國", "巴黎", "马赛", "france", "paris"], "FR"),
    (
        &[
            "荷兰",
            "荷蘭",
            "阿姆斯特丹",
            "netherlands",
            "holland",
            "amsterdam",
        ],
        "NL",
    ),
    (
        &[
            "加拿大",
            "多伦多",
            "多倫多",
            "温哥华",
            "溫哥華",
            "蒙特利尔",
            "canada",
            "toronto",
            "vancouver",
            "montreal",
        ],
        "CA",
    ),
    (
        &[
            "印度",
            "孟买",
            "孟買",
            "新德里",
            "班加罗尔",
            "海得拉巴",
            "india",
            "mumbai",
            "delhi",
            "bangalore",
        ],
        "IN",
    ),
    (
        &[
            "俄罗斯",
            "俄羅斯",
            "莫斯科",
            "圣彼得堡",
            "伯力",
            "新西伯利亚",
            "russia",
            "moscow",
        ],
        "RU",
    ),
    (
        &[
            "土耳其",
            "伊斯坦布尔",
            "伊斯坦布爾",
            "安卡拉",
            "turkey",
            "turkiye",
            "istanbul",
        ],
        "TR",
    ),
    (
        &[
            "马来西亚",
            "馬來西亞",
            "吉隆坡",
            "新山",
            "malaysia",
            "kuala lumpur",
        ],
        "MY",
    ),
    (&["泰国", "泰國", "曼谷", "thailand", "bangkok"], "TH"),
    (
        &["越南", "河内", "胡志明", "vietnam", "hanoi", "ho chi minh"],
        "VN",
    ),
    (
        &["菲律宾", "菲律賓", "马尼拉", "philippines", "manila"],
        "PH",
    ),
    (
        &[
            "印度尼西亚",
            "印度尼西亞",
            "印尼",
            "雅加达",
            "indonesia",
            "jakarta",
        ],
        "ID",
    ),
    (
        &[
            "阿联酋",
            "阿聯酋",
            "迪拜",
            "阿布扎比",
            "united arab emirates",
            "dubai",
        ],
        "AE",
    ),
    (&["瑞士", "苏黎世", "日内瓦", "switzerland", "zurich"], "CH"),
    (&["瑞典", "斯德哥尔摩", "sweden", "stockholm"], "SE"),
    (
        &["意大利", "義大利", "米兰", "罗马", "italy", "milan", "rome"],
        "IT",
    ),
    (
        &[
            "西班牙",
            "马德里",
            "巴塞罗那",
            "spain",
            "madrid",
            "barcelona",
        ],
        "ES",
    ),
    (&["波兰", "波蘭", "华沙", "poland", "warsaw"], "PL"),
    (&["爱尔兰", "愛爾蘭", "都柏林", "ireland", "dublin"], "IE"),
    (&["芬兰", "芬蘭", "赫尔辛基", "finland", "helsinki"], "FI"),
    (&["挪威", "奥斯陆", "norway", "oslo"], "NO"),
    (&["丹麦", "丹麥", "哥本哈根", "denmark", "copenhagen"], "DK"),
    (&["奥地利", "奧地利", "维也纳", "austria", "vienna"], "AT"),
    (
        &["比利时", "比利時", "布鲁塞尔", "belgium", "brussels"],
        "BE",
    ),
    (&["葡萄牙", "里斯本", "portugal", "lisbon"], "PT"),
    (&["捷克", "布拉格", "czech", "prague"], "CZ"),
    (&["匈牙利", "布达佩斯", "hungary", "budapest"], "HU"),
    (&["希腊", "希臘", "雅典", "greece", "athens"], "GR"),
    (&["罗马尼亚", "羅馬尼亞", "romania", "bucharest"], "RO"),
    (&["乌克兰", "烏克蘭", "基辅", "ukraine", "kyiv"], "UA"),
    (&["以色列", "特拉维夫", "israel", "tel aviv"], "IL"),
    (&["沙特", "利雅得", "saudi"], "SA"),
    (&["巴西", "圣保罗", "聖保羅", "brazil", "sao paulo"], "BR"),
    (
        &["阿根廷", "布宜诺斯艾利斯", "argentina", "buenos aires"],
        "AR",
    ),
    (&["墨西哥", "mexico"], "MX"),
    (&["智利", "圣地亚哥", "chile", "santiago"], "CL"),
    (&["哥伦比亚", "colombia"], "CO"),
    (
        &["南非", "约翰内斯堡", "south africa", "johannesburg"],
        "ZA",
    ),
    (&["埃及", "开罗", "egypt", "cairo"], "EG"),
    (&["尼日利亚", "nigeria"], "NG"),
    (&["巴基斯坦", "pakistan"], "PK"),
    (&["哈萨克斯坦", "kazakhstan"], "KZ"),
    (
        &[
            "中国", "中國", "回国", "回國", "上海", "北京", "广州", "深圳", "杭州", "china",
        ],
        "CN",
    ),
];

pub struct ProxyRegionFlag;
impl ProxyRegionFlag {
    pub fn flag(name: &str) -> Option<String> {
        let name = name.trim().to_lowercase();
        let code = RULES
            .iter()
            .find(|(keywords, _)| keywords.iter().any(|word| name.contains(word)))
            .map(|(_, code)| *code)
            .or_else(|| {
                name.split(|ch: char| !ch.is_ascii_alphanumeric())
                    .find_map(|token| {
                        if token == "uk" {
                            return Some("GB");
                        }
                        RULES
                            .iter()
                            .find(|(_, code)| token.eq_ignore_ascii_case(code))
                            .map(|(_, code)| *code)
                    })
            })?;
        code.bytes()
            .map(|ch| char::from_u32(0x1f1e6 + u32::from(ch - b'A')))
            .collect()
    }
    pub fn display_name(name: &str) -> String {
        let mut previous = false;
        for ch in name.chars() {
            let indicator = ('🇦'..='🇿').contains(&ch);
            if previous && indicator {
                return name.to_owned();
            }
            previous = indicator;
        }
        Self::flag(name).map_or_else(|| name.to_owned(), |flag| format!("{flag} {name}"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn region_precedence_and_token_boundaries() {
        for (name, expected) in [
            ("中国香港", "🇭🇰 中国香港"),
            ("Node-UK", "🇬🇧 Node-UK"),
            ("August", "August"),
            ("🇭🇰 HK", "🇭🇰 HK"),
            ("自动选择", "自动选择"),
        ] {
            assert_eq!(ProxyRegionFlag::display_name(name), expected);
        }
    }
}
