const regions: [string, string[]][] = [
  ['HK', ['香港', 'hong kong', 'hongkong']],
  ['TW', ['台湾', '台灣', '台北', '高雄', '新北', '桃園', '台中', 'taiwan', 'taipei']],
  ['MO', ['澳门', '澳門', 'macau', 'macao']],
  ['JP', ['日本', '东京', '東京', '大阪', '名古屋', '福冈', '福岡', '札幌', '京都', '冲绳', 'japan', 'tokyo', 'osaka']],
  ['SG', ['新加坡', '狮城', '獅城', '星洲', 'singapore']],
  ['KR', ['韩国', '韓國', '首尔', '首爾', '釜山', '春川', 'korea', 'seoul']],
  ['AU', ['澳大利亚', '澳大利亞', '澳洲', '悉尼', '墨尔本', '布里斯班', '珀斯', 'australia', 'sydney', 'melbourne']],
  ['NZ', ['新西兰', '新西蘭', '奥克兰', 'new zealand', 'auckland']],
  [
    'US',
    [
      '美国',
      '美國',
      '洛杉矶',
      '洛杉磯',
      '圣何塞',
      '聖何塞',
      '西雅图',
      '西雅圖',
      '纽约',
      '紐約',
      '硅谷',
      '达拉斯',
      '達拉斯',
      '凤凰城',
      '芝加哥',
      '迈阿密',
      '亚特兰大',
      '阿什本',
      '俄勒冈',
      '华盛顿',
      'united states',
      'america',
      'los angeles',
      'san jose',
      'seattle',
      'new york',
      'dallas',
      'chicago',
      'miami',
      'silicon valley',
      'ashburn',
      'phoenix',
      'oregon',
      'usa',
    ],
  ],
  ['GB', ['英国', '英國', '伦敦', '倫敦', '曼彻斯特', 'united kingdom', 'britain', 'england', 'london']],
  ['DE', ['德国', '德國', '法兰克福', '法蘭克福', '柏林', '慕尼黑', 'germany', 'frankfurt', 'berlin']],
  ['FR', ['法国', '法國', '巴黎', '马赛', 'france', 'paris']],
  ['NL', ['荷兰', '荷蘭', '阿姆斯特丹', 'netherlands', 'holland', 'amsterdam']],
  ['CA', ['加拿大', '多伦多', '多倫多', '温哥华', '溫哥華', '蒙特利尔', 'canada', 'toronto', 'vancouver', 'montreal']],
  ['IN', ['印度', '孟买', '孟買', '新德里', '班加罗尔', '海得拉巴', 'india', 'mumbai', 'delhi', 'bangalore']],
  ['RU', ['俄罗斯', '俄羅斯', '莫斯科', '圣彼得堡', '伯力', '新西伯利亚', 'russia', 'moscow']],
  ['TR', ['土耳其', '伊斯坦布尔', '伊斯坦布爾', '安卡拉', 'turkey', 'turkiye', 'istanbul']],
  ['MY', ['马来西亚', '馬來西亞', '吉隆坡', '新山', 'malaysia', 'kuala lumpur']],
  ['TH', ['泰国', '泰國', '曼谷', 'thailand', 'bangkok']],
  ['VN', ['越南', '河内', '胡志明', 'vietnam', 'hanoi', 'ho chi minh']],
  ['PH', ['菲律宾', '菲律賓', '马尼拉', 'philippines', 'manila']],
  ['ID', ['印度尼西亚', '印度尼西亞', '印尼', '雅加达', 'indonesia', 'jakarta']],
  ['AE', ['阿联酋', '阿聯酋', '迪拜', '阿布扎比', 'united arab emirates', 'dubai']],
  ['CH', ['瑞士', '苏黎世', '日内瓦', 'switzerland', 'zurich']],
  ['SE', ['瑞典', '斯德哥尔摩', 'sweden', 'stockholm']],
  ['IT', ['意大利', '義大利', '米兰', '罗马', 'italy', 'milan', 'rome']],
  ['ES', ['西班牙', '马德里', '巴塞罗那', 'spain', 'madrid', 'barcelona']],
  ['PL', ['波兰', '波蘭', '华沙', 'poland', 'warsaw']],
  ['IE', ['爱尔兰', '愛爾蘭', '都柏林', 'ireland', 'dublin']],
  ['FI', ['芬兰', '芬蘭', '赫尔辛基', 'finland', 'helsinki']],
  ['NO', ['挪威', '奥斯陆', 'norway', 'oslo']],
  ['DK', ['丹麦', '丹麥', '哥本哈根', 'denmark', 'copenhagen']],
  ['AT', ['奥地利', '奧地利', '维也纳', 'austria', 'vienna']],
  ['BE', ['比利时', '比利時', '布鲁塞尔', 'belgium', 'brussels']],
  ['PT', ['葡萄牙', '里斯本', 'portugal', 'lisbon']],
  ['CZ', ['捷克', '布拉格', 'czech', 'prague']],
  ['HU', ['匈牙利', '布达佩斯', 'hungary', 'budapest']],
  ['GR', ['希腊', '希臘', '雅典', 'greece', 'athens']],
  ['RO', ['罗马尼亚', '羅馬尼亞', 'romania', 'bucharest']],
  ['UA', ['乌克兰', '烏克蘭', '基辅', 'ukraine', 'kyiv']],
  ['IL', ['以色列', '特拉维夫', 'israel', 'tel aviv']],
  ['SA', ['沙特', '利雅得', 'saudi']],
  ['BR', ['巴西', '圣保罗', '聖保羅', 'brazil', 'sao paulo']],
  ['AR', ['阿根廷', '布宜诺斯艾利斯', 'argentina', 'buenos aires']],
  ['MX', ['墨西哥', 'mexico']],
  ['CL', ['智利', '圣地亚哥', 'chile', 'santiago']],
  ['CO', ['哥伦比亚', 'colombia']],
  ['ZA', ['南非', '约翰内斯堡', 'south africa', 'johannesburg']],
  ['EG', ['埃及', '开罗', 'egypt', 'cairo']],
  ['NG', ['尼日利亚', 'nigeria']],
  ['PK', ['巴基斯坦', 'pakistan']],
  ['KZ', ['哈萨克斯坦', 'kazakhstan']],
  ['CN', ['中国', '中國', '回国', '回國', '上海', '北京', '广州', '深圳', '杭州', 'china']],
];
export function displayNode(name: string) {
  if (/\p{Regional_Indicator}{2}/u.test(name)) return name;
  const lower = name.toLowerCase().trim();
  let code = regions.find(([, words]) => words.some((word) => lower.includes(word)))?.[0];
  if (!code) {
    for (const part of name.toUpperCase().split(/[^A-Z0-9]+/)) {
      if (part === 'UK') {
        code = 'GB';
        break;
      }
      if (regions.some(([iso]) => iso === part)) {
        code = part;
        break;
      }
    }
  }
  return code ? String.fromCodePoint(...[...code].map((letter) => 0x1f1e6 + letter.charCodeAt(0) - 65)) + ' ' + name : name;
}
