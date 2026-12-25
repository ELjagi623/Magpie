# 界面用语规范

用户可见文字（`app/ui/locales/{zh,en}.js`、`crates/core/locales/{zh,en}.toml`）统一使用下表的说法，每个概念只有一个名称。新增或修改文案前先查此表；新概念先在这里定名。

## 术语表

| 中文 | English | 含义与用法 |
|---|---|---|
| 素材卡（复合词中可简称「卡」：清卡、卡内文件、该卡） | card | 相机存储卡或作为来源的文件夹。不用「SD 卡」「memory card / media card」（「读卡器中的存储卡」与硬盘对比时除外） |
| 素材 / 素材文件 | media / media files | 照片、视频及其附属文件。不用「footage」「原片」 |
| 新素材 | new files | 备份对比中没有匹配本地文件的素材 |
| 拷贝 | copy | 从素材卡写入目标文件夹。不用「拷过去 / 拷回来 / 导入」 |
| 续传 | resume | 从中断处继续拷贝 |
| 校验 | verify | 拷贝后重新读取目标文件并比对 |
| 校验算法 / 校验清单 | checksum algorithm / checksum record | 不用「哈希算法」「manifest」 |
| 备份 / 已备份 | backup / backed up | 本地已有的副本 |
| 备份对比 | backup comparison | 素材卡与存储位置的快速比对 |
| 核实 | verify backups / verification | 完整读取素材卡和本地两侧，确认备份内容一致。中文与「校验」区分 |
| 已确认备份 / 未确认备份 | confirmed backup / backup not confirmed | 清卡依据：本次会话中已校验或已核实 |
| 疑似已备份 | possibly backed up | 本地有匹配文件，内容未核实或不一致 |
| 曾拷贝，本地未找到 | previously copied, not found locally | 有拷贝记录，本地文件已不存在，没有备份 |
| 本地副本 | local copy | 存储位置中的对应文件。不用「电脑上的那份」 |
| 清卡 | clear (card) / clearing | 「删除素材文件」和「快速格式化」的统称 |
| 删除素材文件 | delete media files | 清卡方式之一，仅删除已确认备份的素材 |
| 快速格式化 | quick format | 清卡方式之一，清除卡上全部内容 |
| 安全弹出 | eject | |
| 存储位置 | storage location | 保存项目文件夹的根位置。不用「存储根目录」「storage root / folder」 |
| 存储位置预设 | storage location preset | |
| 项目文件夹 | project folder | 「年.月.日 - 项目名」 |
| 目标文件夹 | destination folder | 本次拷贝写入的文件夹 |
| 单一文件夹 | single folder | 文件夹结构：不建子文件夹 |
| 按相机分类 | by camera | 文件夹结构：每台相机一个子文件夹 |
| 按类型分类 | by type | 文件夹结构：RAW、JPEG、VIDEO 各一个子文件夹 |
| 结构模板（界面中可简称「模板」） | folder template | 设置中保存的文件夹结构 |
| 编辑结构 | edit structure | 打开全屏编辑器；其中的连线称「箭头」（arrow），不用「连线」「节点」 |
| 附属文件 | sidecars | XMP、录音备注等，随主文件存放 |
| 保留原始目录结构 | keep original folder structure | 文件夹结构：沿用卡内文件夹 |
| 已登记的卡 | registered cards | 手动添加、此后自动识别的卡。不用「已记住」「remembered」 |
| 未识别的文件 | unrecognized files | 类型未知的文件。不用「认不出」「不认识」 |
| 相机管理文件 | camera management files | |
| 拍摄时间 / 拍摄日期 / 拍摄信息 | capture time / date / information | 不用「素材信息」「shooting date」 |
| 时间校正 | time correction | |
| 选片 | cull / culling | |
| 标记（星级、颜色标签、拒绝） | marks (rating, color label, reject) | 不用「打标」 |
| 保留 | Keep / kept | 失焦筛查中的保留标记 |
| 失焦筛查 | focus check | 不用「失焦分析」 |
| 疑似失焦 | possibly out of focus | |
| 运行日志 | activity log | |

## 写法

- 按钮、标题用动词短语或名词，不用句子；需要后续对话框的按钮以「…」结尾。
- 状态和错误写「结论 + 数字 + 下一步」。不解释实现原理，不写推测性的安慰语。
- 同一信息在一屏只出现一次。
- 必须保留且醒目的内容：未备份文件的数量与清单；删除、格式化、取消拷贝是否可恢复；是否有内容已写入、清除或删除。
- 进行中用「正在…」/ -ing；失败用「无法…」/ Could not、Cannot；不用缩写形式（can't、doesn't）。
- 省略号统一为单个「…」；单句提示、按钮和表格文字句末不加句号，含多个分句的说明加句号。
- 中文引用界面名称用「」，英文正文用直引号。
