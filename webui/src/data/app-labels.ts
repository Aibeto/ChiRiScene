// app-labels.ts: [labels] 规则包 → 展示用应用名（WebUI 内置，不读本机安装状态）
// 规则页只展示 rules.yaml / special_tuned.yaml / fas_whitelist.yaml 里出现的包；
// 应用名随模块维护，避免进页时调用 KernelSU getPackagesInfo（未安装的包也要有名字）。
// 新增规则包时在这里补一行；未收录的包由视图回落为「未知应用」+ 包名。

export const APP_LABELS: Readonly<Record<string, string>> = {
  'com.YoStarJP.Arknights': 'アークナイツ',
  'com.happyelements.silverpalace': '白银之城',
  'com.hypergryph.arknights': '明日方舟',
  'com.hypergryph.endfield': '明日方舟：终末地',
  'com.idreamsky.klbqm': '卡拉彼丘',
  'com.levelinfinite.sgameGlobal': 'Honor of Kings',
  'com.salt.music': 'Salt Player',
  'com.Sunborn.SnqxExilium': '少女前线2：追放',
  'com.taobao.qianniu': '千牛',
  'com.taobao.taobao': '淘宝',
  'com.tencent.lolm': '英雄联盟手游',
  'com.tencent.mobileqq': 'QQ',
  'com.tencent.tmgp.dfm': '三角洲行动',
  'com.tencent.tmgp.sgame': '王者荣耀',
  'com.tencent.tmgp.speedmobile': 'QQ飞车',
  'com.xingin.xhs': '小红书',
  'tv.danmaku.bili': '哔哩哔哩',
  'com.android.incallui': '通话界面',
  'fork.risin42.nagramx': 'NagramX',
  'com.autonavi.minimap': '高德地图',
  'com.microsoft.emmx.beta': 'Edge Beta',
  'com.ss.android.lark': '飞书',
  'com.trim.app': '飞牛',
  'com.android.launcher': '系统桌面',
  'com.baiyang.eet': 'EET 能效测试',
  'com.coolapk.market': '酷安',
  'com.deepseek.chat': 'DeepSeek',
  'com.dragon.read': '番茄免费小说',
  'com.example.pilinara': 'PiliNara',
  'com.microsoft.office.outlook': 'Outlook',
  'com.moondroplab.moondrop.moondrop_app': 'MOONDROP',
  'com.netease.cloudmusic': '网易云音乐',
  'com.oplus.aimemory': '小布记忆',
  'com.perol.pixez': 'PixEz',
  'com.tencent.mm': '微信',
  'com.tencent.qqlive': '腾讯视频',
  'sh.haven.app': 'Haven',
  // ignored_apps 里的系统包：规则列表通常不会为它成组，留一条便于排查
  'com.android.systemui': '系统界面'
}
