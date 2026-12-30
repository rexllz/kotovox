//! Check retention and generalization with fixed, invented prefixes.
//! No recording, microphone, word list or user memory is involved.

use kotovox_core::{config::Paths, context::Preference, lm::LanguageModel};
use kotovox_lm::Llama;
use kotovox_speech::names::literal_choice;

// In each group the first four prompts supply corrections. The last four
// are variants for evaluation only. Slots 0 and 3 refer to the project.
// Keep the sets separate when choosing features or thresholds.
type Group = [&'static str; 8];
const DEVELOPMENT: &[Group] = &[
    [
        "帮我启动",
        "输入的单词是",
        "请用英文写下",
        "现在查一下",
        "今天启动",
        "这两个单词是",
        "用英文写下",
        "麻烦查一下",
    ],
    [
        "请下载",
        "英文拼法",
        "我要写的是",
        "准备打开的是",
        "重新下载",
        "告诉我英文拼法",
        "想要写的是",
        "现在打开的是",
    ],
    [
        "安装",
        "空格隔开",
        "念一遍英文的",
        "告诉我正在运行的",
        "提前安装",
        "请用空格隔开",
        "帮我念英文的",
        "这是正在运行的",
    ],
    ["运行", "拼出单词", "我要拼的词叫", "项目叫", "先运行", "请拼出单词", "第一个词叫", "我们的项目叫"],
    [
        "更新",
        "这两个字",
        "请帮我拼一下",
        "请检查一下",
        "现在更新",
        "输入这两个字",
        "麻烦拼一下",
        "别忘了检查一下",
    ],
    [
        "Git 提交到",
        "准确拼写",
        "英文单词有",
        "项目有",
        "今天提交到",
        "要准确拼写",
        "另一个单词有",
        "这个项目有",
    ],
    [
        "帮我下载",
        "英文要写",
        "英文名称",
        "项目名称",
        "赶紧下载",
        "现在英文要写",
        "给出英文名称",
        "打开项目名称",
    ],
    ["我叫它", "原本是", "英语里的", "代码里的", "我们叫它", "这个原本是", "翻译英语里的", "看看代码里的"],
    [
        "怎么启动",
        "这个短语",
        "我的翻译是",
        "新的版本是",
        "怎么才能启动",
        "朗读这个短语",
        "他的翻译是",
        "你装的版本是",
    ],
    ["帮我打开", "请拼写英文", "单独写", "工程用", "今天打开", "这里拼写英文", "请单独写", "项目工程用"],
    ["请检查", "我要写下单词", "输入英文", "这个是", "现在检查", "这两个单词", "请写出英文", "我说这个是"],
    [
        "please open",
        "please spell",
        "now type in",
        "check in",
        "just open",
        "now spell",
        "please type in",
        "go check in",
    ],
];
const TEST: &[Group] = &[
    [
        "重新编译",
        "所有字母",
        "需要大写的",
        "需要重启的",
        "记得重新编译",
        "念出所有字母",
        "开头大写的",
        "等待重启的",
    ],
    [
        "最新版本",
        "普通词组",
        "我记得它写作",
        "这个插件叫作",
        "检查最新版本",
        "只是普通词组",
        "英语里写作",
        "这个输入法叫作",
    ],
    [
        "修复",
        "空格分开",
        "英文读起来",
        "应用运行起来",
        "马上修复",
        "要用空格分开",
        "中文读起来",
        "先运行起来",
    ],
    [
        "测试功能",
        "例句里",
        "翻译出来",
        "日志导出来",
        "继续测试功能",
        "这条例句里",
        "先翻译出来",
        "把日志导出来",
    ],
    [
        "升级到",
        "原词写成",
        "两个词语",
        "代码仓库",
        "可以升级到",
        "请把原词写成",
        "写下两个词语",
        "这个代码仓库",
    ],
    [
        "导入",
        "中英文",
        "要照着抄一下",
        "要运行一下",
        "现在导入",
        "请区分中英文",
        "这段抄一下",
        "麻烦先运行一下",
    ],
    [
        "项目名是",
        "两个词是",
        "再帮我拼一遍",
        "我想再跑一遍",
        "当时的项目名是",
        "写的两个词是",
        "请拼一遍",
        "先跑一遍",
    ],
    [
        "开始调试",
        "原来的文字",
        "这里指词组",
        "它指的是工具",
        "现在开始调试",
        "保留原来的文字",
        "他指词组",
        "这是一个工具",
    ],
    [
        "接入",
        "按原样写",
        "请用英文说",
        "关于部署说",
        "尝试接入",
        "这个按原样写",
        "先用英文说",
        "我们对部署说",
    ],
    [
        "从仓库拉取",
        "保留空格",
        "在这个短语后面",
        "在我的插件后面",
        "从远程仓库拉取",
        "继续保留空格",
        "英文短语后面",
        "装在插件后面",
    ],
    [
        "源代码在",
        "英文原文",
        "写成两个字",
        "运行的是",
        "我的源代码在",
        "这是英文原文",
        "中间要写成两个字",
        "我上次运行的是",
    ],
    [
        "go to",
        "plain words",
        "two words for",
        "a release for",
        "let us go to",
        "these are plain words",
        "two words for",
        "new release for",
    ],
];

// Additional situations reserved after comparing reversal strategies.
// Editing one prompt must leave the neighboring instructions intact.
const RESERVE: &[Group] = &[
    [
        "运行的服务叫",
        "两个词要小写",
        "按原文逐词输入",
        "刚发布的工具叫",
        "昨晚运行的服务叫",
        "这两个词都要小写",
        "请按原文逐词输入",
        "我们刚发布的工具叫",
    ],
    [
        "我想卸载",
        "我想分开拼写",
        "保留原来两个词",
        "我想重新配置",
        "现在我想卸载",
        "我需要分开拼写",
        "还是保留原来两个词",
        "我要重新配置",
    ],
    [
        "换个版本试试",
        "这个短语可以写成",
        "词典里列出",
        "看这个程序",
        "能不能换版本试试",
        "短语还可以写成",
        "词典中列出",
        "刚才那个程序",
    ],
    [
        "应用商店找找",
        "题目要求分词写",
        "翻译例句里的",
        "启动菜单找到",
        "先在应用商店找找",
        "题目要求分词来写",
        "翻译例句中的",
        "在启动菜单找到",
    ],
    [
        "测试客户端",
        "原句里保留",
        "请分别敲入",
        "测试服务端",
        "本地测试客户端",
        "这段原句里保留",
        "把它分别敲入",
        "这次测试服务端",
    ],
    [
        "给这个库取名",
        "请在两个词之间加空格",
        "正文保留字面意思",
        "这个插件取名",
        "给新库取名",
        "两个词之间要加空格",
        "正文中保留字面意思",
        "给新插件取名",
    ],
    [
        "给仓库建个分支",
        "按两个英文词读",
        "分成两个单词写",
        "把程序升级到",
        "在仓库建个分支",
        "还是按两个英文词读",
        "请分成两个单词写",
        "把客户端升级到",
    ],
    [
        "能帮我编译",
        "能帮我念这两个词",
        "能帮我抄写这个短语",
        "能帮我调试",
        "你帮我编译",
        "帮我念一下这两个词",
        "请抄写这个短语",
        "你帮我调试",
    ],
    [
        "update the library",
        "spell the phrase",
        "write separately",
        "start the app",
        "first update the library",
        "spell this phrase",
        "write them separately",
        "can we start the app",
    ],
    [
        "deploy the package",
        "keep the words",
        "two terms",
        "build the package",
        "redeploy the package",
        "keep both words",
        "two separate terms",
        "rebuild the package",
    ],
    [
        "这个 crate 叫",
        "照着原文输入",
        "保持两个词的拼法",
        "新建一个项目叫",
        "刚才这个 crate 叫",
        "再照着原文输入",
        "请保持两个词的拼法",
        "建一个新项目叫",
    ],
    [
        "打开设置里的",
        "请不要连写",
        "照读英文短语",
        "配置文件是",
        "点开设置里的",
        "这两个不要连写",
        "照读这个英文短语",
        "默认配置文件是",
    ],
];

#[derive(Default)]
struct Score {
    correct: usize,
    total: usize,
}

impl Score {
    fn add(&mut self, correct: bool) {
        self.correct += usize::from(correct);
        self.total += 1;
    }
}

fn evaluate(name: &str, groups: &[Group], model: &mut dyn LanguageModel) {
    let mut early = Score::default();
    let mut original = Score::default();
    let mut varied = Score::default();
    let mut cross = [Score::default(), Score::default()];
    let mut reversed = [Score::default(), Score::default()];
    let mut preserved = [Score::default(), Score::default()];
    let mut restored = Score::default();
    let project = |i: usize| matches!(i % 4, 0 | 3);
    let training: Vec<_> = groups
        .iter()
        .map(|group| group[..4].iter().map(|s| model.correction_features(s).unwrap()).collect::<Vec<_>>())
        .collect();
    let probes: Vec<_> = groups
        .iter()
        .map(|group| {
            group.map(|s| {
                let state = model.begin(s, 0);
                model.prefix_features(s, Some(state)).unwrap()
            })
        })
        .collect();
    for (index, features) in training.iter().enumerate() {
        let right =
            |rank: &Preference, g: usize, i: usize| literal_choice(rank, &probes[g][i]).0 != project(i);
        for [a, b, c, d] in [[0, 1, 2, 3], [0, 1, 3, 2], [0, 2, 3, 1], [3, 1, 0, 2]] {
            let mut rank = Preference::default();
            for i in [a, b] {
                rank.observe(&features[i], project(i));
            }
            for i in [a, b] {
                early.add(right(&rank, index, i + 4));
            }
            for i in [c, d] {
                rank.observe(&features[i], project(i));
            }
            for i in 0..4 {
                // One explicit reversal after both uses were already learned.
                // Start each case from the identical four-edit history.
                let mut changed = rank.clone();
                changed.observe(&features[i], !project(i));
                for (j, offset) in [0, 4].into_iter().enumerate() {
                    reversed[j].add(!right(&changed, index, i + offset));
                    for other in 0..4 {
                        if other != i {
                            preserved[j].add(right(&changed, index, other + offset));
                        }
                    }
                }
                changed.observe(&features[i], project(i));
                restored.add(right(&changed, index, i));

                original.add(right(&rank, index, i));
                varied.add(right(&rank, index, i + 4));
                for other in 0..groups.len() {
                    if index != other {
                        cross[usize::from(project(i))].add(right(&rank, other, i + 4));
                    }
                }
            }
        }
    }
    let correct = early.correct + original.correct + varied.correct;
    let total = early.total + original.total + varied.total;
    println!(
        "{name} {correct}/{total} | after two edits {}/{} | after four edits {}/{} familiar, {}/{} varied",
        early.correct, early.total, original.correct, original.total, varied.correct, varied.total
    );
    for (j, label) in ["original", "varied"].into_iter().enumerate() {
        println!(
            "{name} reversal, {label}: {}/{} changed | {}/{} other uses kept",
            reversed[j].correct, reversed[j].total, preserved[j].correct, preserved[j].total
        );
    }
    println!("{name} after changing back {}/{}", restored.correct, restored.total);
    let [words, names] = cross;
    println!(
        "{name} other groups {}/{} | names {}/{} words {}/{}",
        names.correct + words.correct,
        names.total + words.total,
        names.correct,
        names.total,
        words.correct,
        words.total
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut model = Llama::load(&Paths::from_env().typing_model(), 1)?;
    evaluate("Development", DEVELOPMENT, &mut model);
    if !std::env::args().any(|a| a == "--development-only") {
        evaluate("Test", TEST, &mut model);
        evaluate("Reserve", RESERVE, &mut model);
    }
    Ok(())
}
