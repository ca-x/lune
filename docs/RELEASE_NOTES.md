# 月白 0.5.13 · LUNE 0.5.13

- 在授权设置选择「续期当前授权」，由本机签名验证已安装的在线授权，无需邮箱验证码。设备私钥保留在本机。
- 续期自动沿用版本、邮箱和绑定地址，支持续期价格和专用折扣码。未到期的时长会保留，过期后从收款确认时起算。
- 签发后请在订单中安装新授权。离线授权继续通过文件导入。

# 月白 0.5.12 · LUNE 0.5.12

- 购买页区分不同渠道的沙箱和正式收款。沙箱不展示真实收款码，切换渠道后需重新确认。
- 在「我的授权」验证购买邮箱，即可选择有效的在线授权并安装或切换。更换设备或绑定地址时使用迁移功能。需要商城支持。
- 取消申请和迁移授权改用应用内确认窗口，支持中文和英文。

# 月白 0.5.7 · LUNE 0.5.7

- CupO-X 订阅支持导入 MacCMS 网盘目录，无需安装插件。已经导入过的站长请重新读取并保存订阅，或等待下一次自动刷新。
- 在搜索页输入片名，展开「搜索网盘目录」并选择站点，再选片名即可查看公开的百度、夸克和 UC 分享链接。链接在网盘官网打开，访问权限和播放能力由网盘提供。儿童账号不可用。
- 直播列表支持 UTF-8 和 GBK 编码。M3U 和 TXT 可按线路指定 User-Agent 和 Referer。相同分组、名称和节目单 ID 的频道合并显示，可以手动切换线路，播放失败会依次尝试后续线路。原有收藏仍指向具体线路。

# 月白 0.5.6 · LUNE 0.5.6

- 在「播放源 → 添加配置 → 从订阅导入影视源」粘贴 CupO-X 订阅地址，即可导入苹果 CMS JSON 站点和直播列表，无需插件。保存后可沿用每日自动更新。
- 读取后显示跳过的条目数。网盘目录站、XML 接口和脚本源暂不支持。若 CupO-X 列表中没有可导入的源，刷新会停止并保留原配置。

# 月白 0.5.5 · LUNE 0.5.5

- 修复桌面内容区和外层页面同时出现滚动条的问题，窄屏保存按钮避开底部导航。
- 在「站点管理 → 站点配置 → 视频播放」中，可分别为剧集和电影开启看完后清理，按小时或天设置延迟。两项默认关闭。达到站点已看完阈值后，从最近一次保存进度起计时，后台每小时检查，重看未达阈值时取消本次清理。
- 固定的缓存和观看历史会保留。原有保留天数和容量上限独立生效。单集视频按电影处理，多集视频逐集判断。
- 已安装去广告插件的用户可在插件市场更新到 v0.3.4，支持更多带显式 IV 的 AES-128 点播片头和重复插播。

# 月白 0.5.4 · LUNE 0.5.4

- 播放器移除滚动小窗，保留手动画中画和剧场模式。打开播放设置即可点选倍速，图钉移到设置面板右上角。
- 站点配置有未保存的更改时，长表单底部保留保存入口。手机上的个人资料栏目可左右滑动，账号设置分区改为两列。
- 修复插件自动更新勾选框占满整行的问题，统一原生复选框、单选框尺寸，优化外观选项的文字换行与键盘焦点。

# 月白 0.5.3 · LUNE 0.5.3

- 插件市场新增自动更新，默认关闭。站点所有者可勾选已安装插件，每 6、12 或 24 小时从原仓库检查签名新版，查看最近一次检查结果。卸载或手动上传后需重新勾选。
- 刷新市场时显示旋转反馈，避免重复点击，并适配减少动态效果偏好。

# 月白 0.5.2 · LUNE 0.5.2

- 观看历史默认将进度达到 90% 的剧集视为已看完，优先续播同源下一集并保留该集进度。可在「站点配置 → 视频播放」调整阈值（1%–100%），不改写原始观看记录。
- 从历史页重看已看完的剧集时，不再自动创建缓存任务，仍可手动缓存。
- 修复点击全屏等播放器按钮后左右方向键无法快进、快退的问题。
- HLS 去广告插件已独立更新至 v0.3.2，支持识别部分 AES-128 片源中的重复明文插播。请在插件市场更新，已缓存的旧视频需重新缓存。

# 月白 0.5.1 · LUNE 0.5.1

- 插件市场下载代理支持 SOCKS5 和 SOCKS5H。下载代理与 GitHub Release 加速代理可在保存前分别通过 Cloudflare 测试，逐项显示耗时。仅允许 GitHub 的加速服务可能无法通过此测试。
- 手动安装插件改用紧凑的文件选择按钮，选择后显示文件名或文件数量。
- 缓存选集用水位和百分比显示进度，分片数与缓存速度移到选集下方，避免长数字溢出。
- 桌面全屏标题栏完整铺开，不再显示防误触锁。触屏保留透明锁图标和 44 像素点按区域。

# 月白 0.5.0 · LUNE 0.5.0

- 插件可以自带标准 HTML 页面。内置页面随月白提供，也可用独立附件 `lune-plugin-pages.tar.gz` 和 `LUNE_PLUGIN_PAGES` 更新；市场插件的页面随签名包升级。原设置入口与已有配置保留。详见 [页面部署与回滚](https://github.com/ca-x/lune/blob/v0.5.0/docs/PLUGIN_PAGES.md)。
- 「一起看」新增月下群山、日出云海和青松映湖三种背景，按账号保存，大厅和房间共用。
- 家长控制可以为每个孩子单独设置当天额度用完后的行为：保持登录、停止播放并显示小螃蟹休息页（默认），或登出所有设备、次日才能重新登录。请将家长控制插件更新至 v0.3.1。
- 自动选源会检查缓存能否从续播点连续播放，并按任务 ID 复用。修复换源时的集数错配、缓存缺口和失效任务反复重试问题。
- HLS 去广告改进带 ID3 的分片识别、广告标记解析和部分不支持范围请求的来源采样。建议更新 HLS 去广告插件至 v0.3.0。
- 升级前请备份数据库及数据目录。本版将数据库结构升级到版本 8；回退旧版月白时需要恢复升级前的数据库。

# 月白 0.3.55 · LUNE 0.3.55

- 插件市场兼容已带 GitHub 目标域名的加速前缀，原有设置直接生效。安装和更新时显示实际下载进度与验签状态。
- 站点所有者可上传同一发行版的插件文件与签名材料进行离线安装。

# 月白 0.3.54 · LUNE 0.3.54

- 插件市场新增站点级下载代理和 GitHub Release 加速设置，支持按行添加多个服务器。
- 小果视频源按权限区分普通与 18+ 片源，修正自动更新开关的窄屏布局。单个片源加载失败时可重试或切换到全部片源。

# 月白 0.3.53 · LUNE 0.3.53

- 专业版和旗舰版可安装「小果视频源」，添加订阅后即可在现有片库中搜索、选集和播放。成人片源遵循当前账号的 18+ 设置。
- 插件提供的片源会在名称旁显示拼图图标，方便在播放源列表和片库选择器中辨认。
- 订阅管理支持一键添加预设和导入自定义地址。每条订阅可单独开启每日更新，也可手动刷新。刷新失败时保留上一次成功的清单。

# 月白 0.3.52 · LUNE 0.3.52

- 自动选源优先复用同片同集的兼容缓存，结合续播位置、清晰度和去广告设置选择片源。多个设备同时观看同一集时可共用自动缓存任务。
- 手动选源时，如果另一个片源的缓存可从当前位置续播，播放器会显示缓存比例，可一键切换或继续使用当前源。
- 媒体缓存页支持边下边播，点击播放会直接读取选中的缓存任务。已完成的缓存可在原片源目录离线时播放。
- 修复 HLS 中带引号的密钥和初始化分片地址解析，改进加密视频和 fMP4 缓存的可播放区间判断。

# 月白 0.3.51 · LUNE 0.3.51

- 观看历史将相邻的同片同集记录合为一条。点击卡片从最近播放的片源续播，也可展开查看各片源的观看时间和进度。
- 同一账号在多个设备观看不同影片或剧集时，每集的进度分别保留。既有观看记录自动沿用。
- 搜索、片库、观看历史、收藏、直播等页面的空状态加入适合各场景的 Hairline 线框插图。儿童登录页的小螃蟹支持悬停、点按和键盘打招呼，适配系统的减少动态效果设置。

# 月白 0.3.49 · LUNE 0.3.49

- 播放器将全屏锁命名为「防误触锁」，将控制栏固定开关命名为「始终显示控制栏」，方便区分两项操作。
- 更正授权对比中自托管版的家长控制可用性。

# 月白 0.3.48 · LUNE 0.3.48

- 本地片库海报墙和影视筛选可查找多级目录。改进带发行标记、片名别名、分季目录和纯集号文件的识别。
- 支持使用影片目录中的本地 JPEG 海报。豆瓣建议缺少匹配时会补查移动搜索和条目别名，继续使用账号选定的线路。
- 加快 SMB 大文件的音轨探测和转码读取。切轨时保持当前播放位置，备用音轨缓冲完成后继续播放。音轨和本地海报缓存随扫描发现的文件变更更新。
- 修复桌面全屏时片名和「下一集」遮挡右上角锁按钮的问题。

# 月白 0.3.47 · LUNE 0.3.47

- 导航、页面和插件统一为「本地片库」。首页片库的快捷入口保留云盘。
- 本地片库沿用「发现」的筛选控件，支持电影、连续剧和年代筛选。目录树默认收起，按账号记住开关，侧栏和滚动条随主题切换。
- 海报墙将识别到的连续剧合为一张卡片。打开后在当前网页的共用播放器中选集或自动连播，文件列表保留逐集浏览。
- 通用播放器只在有多条可用音轨时显示底栏音轨按钮。SMB 备用音轨转码复用文件连接，减少大文件快进后切轨的等待，启动失败时恢复原音轨。

# 月白 0.3.46 · LUNE 0.3.46

- NAS 片库新增默认海报墙，使用图标即可切回原来的文件列表。两种视图共用来源、搜索和可展开的目录树。齿轮按钮进入连接设置。
- SMB 添加与编辑按存储位置和访问凭据分组。共享地址与扫描子目录可分开填写，也支持粘贴完整地址。新增连接可保存后立即扫描。
- 启用豆瓣片单的 NAS 片库通过 `mediascrape` 自动匹配海报和影片资料。剧集可按季集标记和上级目录识别，站长可手动更正。
- NAS 播放使用统一播放器。可切换嵌入式音轨，保留视频进度。容器自带 FFmpeg，直接运行二进制时需安装 `ffmpeg` 和 `ffprobe`。

# 月白 0.3.45 · LUNE 0.3.45

- 懒猫移动端顶栏紧贴系统状态栏，修复重复留白。iOS 根据宿主提供的位置为原生关闭按钮让位，Android 由宿主管理状态栏边界。顶栏和底栏采用与页面主题一致的实底，保留安全区和触控面积。

# 月白 0.3.44 · LUNE 0.3.44

- 片库可切换海报墙，播放页可切换简洁布局。海报墙对齐同排片名和片源信息，补充键盘焦点与触屏反馈。两项布局均可设置个人偏好或跟随站点，个人选择随账号保存。
- 手机布局压缩片库页首，并将焦点影片翻页放到海报底部。播放页把画面和常用操作放在更靠前的位置，选集和底栏使用更大的触控区域。
- 「插件 → HLS 去广告设置」集中管理自动识别、指纹学习和手写规则。更新 HLS 去广告插件至 0.2.4 后，可按片源使用关键词或正则匹配 HLS 分片地址。自动和手写规则可以同时开启，在线播放和视频缓存共用这些设置。
- HLS 去广告插件 0.2.5 另有「内置广告关键词」开关，可与自动识别和手写规则组合使用。
- 懒猫 iOS 客户端里的顶栏、播放器和底部导航适配状态栏、关闭按钮与屏幕安全区。支持相应接口时，iOS 播放设置可调系统音量和屏幕亮度，Android 可同步状态栏配色并适配键盘，两个客户端的点播与直播支持宿主窗口全屏。
- 发现页新增豆瓣电影 Top 250 和 TMDB 电影高分榜。
- 播放页可以直接追踪新集，无需先留下观看记录。账户菜单提示未读更新，也可直达「追更与提醒」。通知显示本次新增集数，能确认集号时可以直接播放新集。已关注的剧集可以打开或取消追更。
- 补充 18+ 分类标签，兼容繁体、全角和 HTML 实体写法。CMS、TVBox 和短剧使用相同的分类规则。
- 快捷搜索和搜索结果支持用拼音首字母查找近期、已浏览或保存在个人片库里的中文片名。桌面滚动条移到顶栏下方，并匹配站点主题。
- 播放器的方向键默认跳 5 秒，`J` / `L` 跳 10 秒，数字 `0`–`9` 跳到 0%–90%。拖动进度条时预览目标时间，松手跳转。点击时钟可在已播和剩余时间之间切换。
- 桌面画面单击播放或暂停，双击进入或退出全屏。悬停音量图标时可用滚轮调节音量。浏览器记忆音量和静音状态，支持网页音量控制时，点播的播放与暂停会淡入淡出。
- 手机单击画面中央播放或暂停，双击中央切换全屏，双击两侧快退或快进，长按临时以 2× 播放。全屏可锁定播放控件，横滑预览进度，左右竖滑分别调节亮度和音量。支持相应设备接口时，懒猫 iOS 手势调节系统亮度和音量。
- 支持桌面剧场模式、滚动小窗、浏览器画中画和 Media Session 系统媒体控制。HLS 有多档画质时，默认自动选档，可手动切换。可用字幕也在「画面与声音」里选择。
- 片头片尾沿用全剧和单集时间设置，可用当前播放位置标记。已设置的区间会标在时间轴上，可分别选择自动或手动跳过。连播提供倒计时、立即播放和留在本集。载入弹幕后可按时间戳跳转，进度条上方显示弹幕密度。
- 「播放器设置 → 书签」可以记录当前时间和备注，之后跳回该位置。书签保存在当前浏览器，按账号、片源和剧集保存。

# 月白 0.3.43 · LUNE 0.3.43

- 插件市场遇到 GitHub 暂时不可用时，会继续显示最近一次通过签名验证的目录和本地已安装插件。市场页面打开时会自动重试，网络恢复后目录自动补齐。
- 「刷新市场」可主动重新检查 GitHub，连续刷新会共用近期结果。

# 月白 0.3.42 · LUNE 0.3.42

- HLS 去广告插件 0.2.3 支持首播过滤。开启主开关后，同一片单中两处独立插播通过时间轴和编码复核即可跳过。自动学习用于保存跨作品确认的规则，已确认指纹可在后续播放中单独命中。
- 调整播放器的播放、片头片尾、下载和弹幕面板。下载面板用剧集编号旁的图标标记已缓存，并可直达现有缓存管理页。

# 月白 0.3.41 · LUNE 0.3.41

- HLS 去广告插件新增「自动学习广告指纹」开关，默认关闭。需要 HLS 去广告插件 0.2.2 或更新版本。
- 启用后，同一插播在同一片源的三个不同作品中通过探测和时间轴复核才会确认，第三次有效观察即可跳过。在线播放、边下边播和手动缓存共用过滤规则。

# 月白 0.3.40 · LUNE 0.3.40

- 开启 HLS 去广告插件后，边下边播和手动缓存也会先过滤 HLS 分片清单。识别出的广告分片不会下载，播放命中经过过滤的缓存时也会显示跳过广告的提示。
- 旧缓存继续保留。开启去广告后，播放优先使用与设置匹配的缓存，没有匹配缓存时通过片源中继过滤。启用自动缓存后，播放时会建立符合当前设置的缓存。

# 月白 0.3.39 · LUNE 0.3.39

- 小屏播放器保留全屏和网页全屏按钮，倍速、片头片尾等工具可从播放器设置打开。
- 关闭 18+ 内容时，混合片源中标为「情色」或「写真热舞」的影片也会过滤。继续加载或返回搜索结果时，这些条目仍然隐藏。

# 月白 0.3.38 · LUNE 0.3.38

- 「插件」新增插件市场，可按名称、ID 或仓库搜索。站长可在线安装、更新和卸载，锁形图标说明插件的授权档位。LUNE 验证发布证书、清单签名和安装包哈希后再加载插件。
- HLS 去广告与家长控制独立发布，均需要 Professional 或 Ultimate。安装 HLS 去广告后，可在插件设置启用。受支持的 HLS 点播经服务器中继去掉广告时，播放器下方会短暂提示。家长控制迁至市场，升级后安装即可继续使用保留的儿童账号和规则。

# 月白 0.3.37 · LUNE 0.3.37

- 当前影片或剧集完整缓存到服务器后，播放器的灰色进度条会铺满，橙色进度继续显示实际播放位置。切换到未完整缓存的剧集时，灰条显示浏览器缓冲进度。
- 播放时自动创建缓存任务后，播放器会刷新缓存状态，整集缓存完成时无需重开页面即可看到更新。

# 月白 0.3.36 · LUNE 0.3.36

- 自动选源在关闭并行选源时仍会比较排名前两个片源。桌面测速使用 256 KiB 样本和 2.5 秒时限，并行测速在首个有效结果后最多再等 800 毫秒。近期播放失败的片源会在 30 分钟内排到后面，成功播放后清除记录。
- 已启用服务器视频下载插件的账号可边缓存边播放 HLS 剧集。缓存从播放位置向后下载并随拖动调整，可按段查看进度。已缓存的段从磁盘读取，缺失时按需回源。播到还剩约 90 秒时预约下一集。
- 后台增加默认开启的「播放时自动缓存」开关。手动暂停的缓存保持暂停，缺失分片播放时直接回源。修复已完整下载的 HLS 分片因长度校验被误判失败的问题。
- 边下边播和自动缓存适用于专业版和旗舰版。自托管版继续支持手动和批量缓存及完整缓存播放，并保留 2 个并发任务的上限。专业版最多 8 个并发任务，旗舰版不设授权并发上限。

# 月白 0.3.35 · LUNE 0.3.35

- 发现页按电影、剧集、动漫、综艺和纪录片显示适用的筛选项。纪录片固定查询豆瓣纪录片，可按地区、年代和榜单筛选。
- 修复地区、年代、题材与排序组合时的请求参数，浏览器自定义代理也会带上完整筛选条件。电影「冷门佳片」使用豆瓣独立榜单，支持按地区筛选。

# 月白 0.3.34 · LUNE 0.3.34

- 修复订阅片源未单独填写浏览器标识时，搜索和详情请求不带 `User-Agent` 而被部分资源站返回 403 的问题。未配置时统一使用 `Lune/<版本>`，片源显式配置的标识仍优先。
- 媒体中继、订阅搜索和整集缓存共用同一默认标识，避免不同请求路径行为不一致。

# 月白 0.3.33 · LUNE 0.3.33

- 服务端媒体缓存并行下载 HLS 分片，按站点回源档位使用 2、4 或 8 路并发；单个分片支持超时重试，失败任务续跑时校验已完成分片的内容摘要。
- 缓存任务记录码率偏好：后台缓存多码率 HLS 时按 `BANDWIDTH` 选低、中、高码率变体；切换档位后旧缓存不会误命中，站点设置会校验该选项。默认播放仍由播放器按带宽自动切换码率。
- 播放时更新缓存条目的最近访问时间，用于按最近使用淘汰；未命中统计只计入真正没有缓存的播放请求。
- 人物作品页增加返回入口，缓存画质下拉补齐标签与说明文字的无障碍关联。

# 月白 0.3.32 · LUNE 0.3.32

- 新增独立的演员、导演作品页。影片信息里的姓名链接按身份进入人物页，不再走普通片名搜索。
- 人物接口按演员或导演字段核对姓名，过滤同名、同音以及书籍、音乐等无关条目，并提供分页与代理回退。
- 人物作品海报接入豆瓣图片代理，解决了新域名海报无法显示的问题。

# 月白 0.3.31 · LUNE 0.3.31

- 首页豆瓣片单按电影、剧集、动漫、综艺分别加载。
- 点击片库搜索结果即可使用已找到的片源播放。搜索页移除「相关作品」，影片信息保留演员、导演搜索入口。
- 媒体缓存管理页和已完成任务均可打开播放器。切换到已缓存剧集时，播放器优先读取对应的服务端缓存。

# 月白 0.3.30 · LUNE 0.3.30

- 离线缓存新增并发控制：同一账号可配置同时缓存多集，仍受全局任务上限约束；批量选中的剩余剧集自动排队，不再报错中断。
- 多集缓存任务与下载页共用「排队中」状态，进度显示按已下载字节与总字节计算，未开始任务不再显示为 0%。
- 修复发现页分类榜单在组合筛选时误改请求路径的问题；标签片单仍支持组合筛选，分类榜单保持原有接口。
- 搜索页新增人员作品区块：按演员或导演搜索时，直接列出豆瓣上的相关影视作品。

- Offline caching gains concurrency controls: one account may cache several episodes at once within the global job limit, and the rest of a batch queues up instead of failing.
- Batch cache jobs and the downloads page share a Queued state. Progress uses downloaded versus total bytes, and jobs that have not started no longer show 0%.
- Fix Discovery chart listings changing their request path under combined filters; tagged lists still combine filters while chart mode keeps its original endpoint.
- Search adds a people section: searching an actor or director lists their Douban filmography.

# 月白 0.3.29 · LUNE 0.3.29

- 离线缓存改为服务端媒体缓存。在播放器里选中剧集即可在服务器缓存整集，关闭浏览器后任务继续，服务重启后自动续跑。
- 已缓存的剧集播放时直接使用服务器分片，不再等待回源。片源地址或配置变化后旧缓存自动失效。
- 下载页新增「媒体缓存」标签，显示容量、条目、命中率和最近播放时间，支持固定、删除和清理未固定缓存。
- 站点设置的视频播放页可配置缓存上限与保留天数。超过上限时先清理过期条目，再按最近访问淘汰。
- 豆瓣发现页的「分类榜单」和「标签片单」统一为同一套筛选面板，地区、年代、类型和分类可以组合。
- 影片信息新增导演和演员，点击姓名可搜索该人的相关影片。

- Offline caching now runs on the server. Pick episodes in the player and the server caches whole episodes; closing the browser does not stop it, and unfinished jobs resume after a restart.
- Cached episodes play from server segments without waiting for the source. Changing the source address or configuration invalidates the old cache.
- Downloads gains a Media cache tab with capacity, entries, hit rate and last-played time, plus pin, delete and clear-unpinned actions.
- Playback site settings control the cache limit and retention. Over the limit, expired entries go first, then the least recently used.
- Douban Category charts and Tagged lists now share one filter panel, so region, decade, genre and chart combine.
- Title information shows director and cast; each name links to a search for that person.

# 月白 0.3.28 · LUNE 0.3.28

- 视频下载面板改造成批量离线缓存。点击集数选择缓存范围，一次提交多集，任务按顺序排队。剧集网格显示排队、检查、下载和失败状态，支持本页全选、清空和取消排队。
- 批量任务与下载任务页共用同一列表；进行中禁用重复提交，单集失败不阻断后续剧集。
- 播放器设置保留原有下载格式、镜像和服务器下载入口。

- The video download panel is now a batch cache workspace. Pick episode numbers, submit them together and let tasks run one at a time. The episode grid shows queued, checking, downloading and failed states, with select-page, clear and cancel-queued actions.
- Batch jobs appear in the same download task list. Repeated submissions are blocked while a batch runs, and a failed episode does not stop the remaining queue.
- Existing download format, verified mirrors and server download options remain in the panel.

# 月白 0.3.27 · LUNE 0.3.27

- 播放器控制栏去掉多余的「更多」入口。固定播放控件改为常驻图钉按钮，直接显示当前状态；弹幕入口只在站点启用弹幕时显示。
- 补充浏览器回归，确认固定按钮可见且弹幕未启用时不显示入口。

- Remove the redundant More menu from the player controls. Keep controls visible is now a persistent pin button that shows its state. The danmu entry only appears when danmu is enabled on the site.
- Add browser coverage for the visible pin and the hidden danmu entry when disabled.

# 月白 0.3.26 · LUNE 0.3.26

- 修复发现页标签片单筛选结果不准确的问题。地区、年代和类型改用豆瓣推荐接口，组合筛选会同时传入所有维度，单个标签如「恐怖」「2024」也能返回影片。
- 筛选条件分别保存在 URL 中，可分享、可后退，切换某一维不会清掉其它维度。
- 补充筛选组合的浏览器回归：单维、两两组合、三维组合以及点击入口均验证有结果。

- Fix inaccurate filters on Discovery tagged lists. Region, decade and genre now use the Douban recommendation endpoint. Combined filters send every dimension at once, and single tags such as Horror or 2024 return titles again.
- Filters stay in the URL independently, so links are shareable and changing one dimension keeps the others.
- Add browser regression coverage for single, pairwise and three-way filter combinations, plus the click flow.

# 月白 0.3.25 · LUNE 0.3.25

- 播放器设置入口改为控制栏常驻图标：播放与缓冲、片头片尾、视频下载分别打开独立面板。更多菜单收纳固定播放控件和弹幕开关。固定控件改为图钉按钮，状态即时可见。
- 设置面板保持右对齐并抬到控制栏上方，避免遮挡操作按钮；高度和分组间距收紧，减少滚动。
- 修复重复页签、面板焦点回归和控制栏按钮被设置面板拦截的问题。
- 发现页「标签片单」新增地区、年代和类型筛选，覆盖更多国家和年代。每个维度作为一个豆瓣标签查询，URL 可分享。
- 站点设置「搜索」新增「发现页直接进入影片搜索」开关。开启后点击发现页海报直接进入影片搜索，关闭时打开条目详情。

- Player settings now use persistent control-bar icons for playback and buffering, intro and outro, and video downloads. Each icon opens its own panel. The more menu keeps the pin and danmu toggles. The pin control shows its state directly.
- The settings panel stays right-aligned above the control bar, so it no longer covers controls. Tighter group spacing reduces scrolling.
- Fix duplicate tabs, focus return after closing a panel, and pointer interception by the settings panel.
- Tagged Douban lists gain region, decade and genre filters, covering more countries and years. Each dimension maps to a Douban tag and stays shareable in the URL.
- Site settings now include an "Open film search directly from discovery" switch under Search. When on, a discovery poster opens film search; when off, it opens the title details.

# 月白 0.3.24 · LUNE 0.3.24

- 播放器快捷键在视频、播放器控件和页面空白处都能使用。新增 Shift + ← / → 跳转 5 倍步长、J / L 前后 10 秒、Home / End 跳到开头或结尾、暂停时 , / . 逐帧步进。跳转和音量变化在画面上短暂提示。
- 暂停期间继续预读。HLS 暂停时缓冲目标提高到 180 秒（手机 90 秒），恢复播放不卡顿。省流策略保持原有上限。
- Chromium 新版会报告支持原生 HLS 但不走 MSE，导致 hls.js 的缓冲和音轨策略失效。现在 Chromium 系浏览器固定使用 hls.js，Safari 和 iOS 保持原生播放。
- 播放器设置面板按「常规、快进与后退、画面与声音、网络与缓冲」分区，开关改为右侧切换。片头片尾、视频下载和弹幕面板使用相同的分区样式。快捷键说明改为按键对照表。
- 修复点击视频后再按快捷键无响应、网页全屏时快捷键被当作对话框屏蔽的问题。

- Player shortcuts work on the video, the player chrome and the page background. Shift + ← / → seeks five steps, J / L seeks 10 seconds, Home / End jumps to the start or end, and , / . steps frames while paused. Seeks and volume changes show a brief notice.
- Paused playback keeps reading ahead. The HLS buffer target rises to 180 seconds while paused (90 on phones), so resuming does not stall. Data saver keeps its ceiling.
- Recent Chromium reports native HLS support without exposing it through MSE, which skipped hls.js buffering and audio track handling. Chromium browsers now always use hls.js. Safari and iOS keep native playback.
- Player settings are grouped into General, Seek, Picture and sound, and Network and buffering, with toggles on the right. Intro & outro, Video downloads and Danmu use the same grouped layout. The shortcut list is now a key reference table.
- Fix shortcuts not responding after clicking the video, and being blocked as a dialog while in web fullscreen.

# 月白 0.3.23 · LUNE 0.3.23

- 弹幕支持配置自建 API 服务器。站点配置「视频播放」可填写服务器地址和可选 token，请求超时可在 1–30 秒间调整。未启用自建时沿用内置服务。
- 「填入内置服务」标签一键把内置地址和 token 写入配置。「测试连接」按当前草稿探测搜索和剧集接口，只有站长可发起。

- Configure a custom danmu API server under Playback in site settings, with an address, optional token, and a 1–30 second request timeout. The built-in service stays the default.
- The built-in service label fills its address and token into the fields. Test connection probes the search and episodes endpoints against the current draft; only the site owner can run it.

## 月白 0.3.22 · LUNE 0.3.22

- 站点配置改为横向标签，分别管理基本信息、搜索、内容权限、视频播放和个人订阅。切换标签保留未保存的更改。
- 发现服务按豆瓣、TMDB、YouTube 和 AI 推荐分开，每项服务可就地测试连接。PanSou 的连接测试移到站点配置的「搜索」。

- Site settings use horizontal tabs for general settings, search, content access, playback, and personal subscriptions. Unsaved edits carry across tabs.
- Douban, TMDB, YouTube, and AI recommendations each have a tab with a connection check. Test PanSou under Search in Site settings.

## 月白 0.3.21 · LUNE 0.3.21

- 播放器新增自动、省流和稳播策略，HLS 缓冲随倍速、码率和带宽调整。
- 切换片源时可测速并排序，查看首包延迟、有效吞吐和近期分片表现。
- 视频播放新增已验证分段缓存，合并同时回源的同一分片请求。站点设置提供回源档位滑块，实际并发随需求和内存预算调整。
- 站长可在视频播放设置里启用弹幕。
- 直播频道栏在侧边分隔线上提供展开和收起按钮，也可从「选台」打开浮动频道列表。

- Choose Automatic, Data saver, or Smooth playback. HLS buffering adapts to playback speed, bitrate, and bandwidth.
- Measure and sort sources by first-byte latency, effective throughput, and recent segment delivery.
- Verified segments share one origin fetch and can be reused from memory. Site owners can adjust the fetch profile with a slider. Actual concurrency follows demand and the memory budget.
- Enable danmu in the site's video playback settings.
- Use the divider button to expand or collapse the Live TV channel sidebar. Open the floating channel list from the player controls.

## 月白 0.3.20 · LUNE 0.3.20

- 改进手机横竖屏的视频播放。点播、直播和儿童模式共用「适应」和「铺满」控制，直播频道栏可从播放器右侧展开或收起。
- 站点管理支持配置多个登录提供商，含 Google、GitHub 和自定义 OIDC。可按部署设置允许站长通过 OIDC 初始化或绑定账号。首次设密可跳过，站内会提醒站长补设。
- 用户组支持按来源筛选和批量选择，站长可以设置新 OIDC 用户的片源范围。自托管版支持 3 组，专业版支持 6 组，旗舰版不限。
- 旗舰版站长可允许成员添加个人影视订阅。每个账号可在「我的播放源」添加、刷新和移除自己的来源。
- 懒猫全新安装跳过部署向导。旧站沿用现有账号，部署参数可用于临时恢复密码和管理 OIDC。

- Mobile video adapts to portrait and landscape. On-demand video, Live TV and kids mode share fit and fill controls. Open or collapse the live channel list from the right edge of the player.
- Configure multiple sign-in providers, including Google, GitHub and custom OIDC. Deployment options control OIDC setup and identity linking for the site owner. Owners can set a local password during setup or follow the in-app reminder later.
- Filter and bulk-select sources for a user group. Set the default source access for new OIDC accounts. Selfhost supports three groups, Professional supports six and Ultimate has no group limit.
- Ultimate site owners can let members add personal video subscriptions. Members can add, refresh and remove their sources under **My playback sources**.
- Fresh LazyCat installs skip the deployment wizard. Existing sites keep their accounts. Deployment parameters remain available for account recovery and OIDC settings.

## 月白 0.3.19 · LUNE 0.3.19

- 播放影片时，电脑和手机的主导航继续高亮「片库」。修复「发现」的浏览方式下拉框，支持鼠标点击、触屏点选和键盘切换。
- 点播、直播和儿童模式共用播放器，控制栏提供网页全屏和浏览器全屏。
- 「授权信息」弹窗切换页签时保持高度，短屏可滚动查看详情。
- 豆瓣图片、Bangumi 数据和 Bangumi 图片支持自动选路。当前线路临时不可用时尝试备用线路。
- 自动备份支持按分钟间隔执行，也可设置每天的固定 UTC 时刻。

- Keep Library highlighted in desktop and mobile navigation during movie playback. Discover's browse menu works with mouse, touch, and keyboard.
- On-demand video, Live TV, and kids mode share a player with web fullscreen and browser fullscreen controls.
- Keep the license information dialog steady when switching tabs. Details scroll on short screens.
- Douban images, Bangumi data, and Bangumi images can switch routes automatically when the current route is temporarily unavailable.
- Schedule remote backups at a recurring interval or a fixed daily UTC time.

## 月白 0.3.17 · LUNE 0.3.17

- 修复从搜索返回片库时偶发的封面闪现。调整片源权限后，片库和搜索会按当前权限刷新。
- 切换主导航标签时记住各页的浏览位置。返回时恢复页码、滚动位置和已展开的列表。

- Fix a brief poster flash when returning from search to the library. The library and search refresh when source permissions change.
- Main navigation tabs remember where you left off. Returning to a tab restores the page number, scroll position, and expanded list.

## 月白 0.3.16 · LUNE 0.3.16

- 对齐直播页的管理入口、直播源选择器和频道筛选控件。窄屏时将直播源操作放到标题下方。
- 移除「发现 → 纪录片」中没有可选条件时的空白筛选栏。

- Align the source management link, source selector and channel filters on Live TV. On narrow screens, source controls sit below the heading.
- Hide the empty filter panel in Discover when Documentaries has no filter options.

## 月白 0.3.15 · LUNE 0.3.15

- 在片库按 `Ctrl+K` 或 `⌘K` 打开快捷搜索。中文片名支持拼音首字母联想。
- 在触屏上双击视频画面左侧或右侧，按播放器设置中的步长快退或快进。
- 视频播放中断后，智能选源可在当前线路恢复失败时切到同一集的可用线路，并接着上次播放的位置继续。
- 「发现」新增纪录片分类，可查看豆瓣纪录片片单。
- TVBox 连接页显示电视使用的地址。通过设备令牌验证后可复制配置地址或显示二维码。
- 直播订阅支持自定义名称。频道栏可收起后从右侧浮动打开，播放页可直接收藏当前频道，也支持网页全屏。
- 直播页新增「继续观看」。同一个账号换设备后，可以回到最近播放的频道。
- 「关于」集中显示授权版本和状态。点击 Info 图标可在当前授权和版本差异之间切换。站长可从齿轮导入、移除授权并设置到期提醒。

- Open quick search with `Ctrl+K` or `⌘K`. Chinese titles support Pinyin initials.
- Double-tap either side of the video on a touchscreen to seek by the interval set in the player.
- If the current video source cannot recover, Smart Source can switch to an available source for the same episode and resume playback.
- Discover has a dedicated category for Douban documentaries.
- TVBox setup shows the address used by the TV and offers a copyable URL and QR code after token verification.
- Name live subscriptions, open the channel list from a collapsed side panel, favorite the current channel, and expand live video to fill the web viewport.
- Live TV remembers the last channel you started watching. Select **Continue watching** on any device signed in to the same account.
- About shows the active edition and license status. The information dialog lists the current license and compares editions. Site owners can use the gear to import or remove a license and set expiry reminders.

## 月白 0.3.14 · LUNE 0.3.14

- 「一起看」同步当前登录用户名。房间内改名后，在线成员立即看到新名字，房主保留播放控制权限。
- 新增 Selfhost、专业版和旗舰版离线授权。站长可在「关于」查看有效期、允许的域名及账号名额，并导入升级文件。
- 专业版绑定一个具体域名，旗舰版也可用 `*` 允许任意域名。域名限制覆盖登录、会话和视频播放。个人非商业自托管与商业授权的使用条件见仓库许可条款。

- Watch Together updates participant names live when a sign-in name changes. Hosts keep their playback controls.
- Offline licensing adds Selfhost, Professional and Ultimate. The owner can check expiry, allowed domains and account capacity in About and import an upgrade file.
- Professional licenses require one hostname. Ultimate licenses can also use `*` for any domain. Domain restrictions cover sign-in, active sessions and video playback. See the software license terms for personal self-hosting and commercial use.

## 月白 0.3.13 · LUNE 0.3.13

- OIDC 登录读取标准用户名和昵称。用户名已被占用时，登录完成后可挑选一个经过可用性检查的建议，也可自行输入。
- 账号设置支持自助修改一次登录用户名。管理员可多次修改其有权管理的账号。改名保留原会话、收藏和观看记录。
- 数据库升级和加密备份包含新的用户名及改名状态，并支持恢复旧版备份。

- OIDC sign-in reads standard username and nickname claims. If the username is taken, choose an available suggestion or enter your own after signing in.
- Members can change their sign-in username once. Administrators can rename the accounts they manage as needed. Sessions, favorites, and watch history stay with the account.
- The database upgrade and encrypted backups preserve sign-in names and rename history. Older backups remain supported.

## 月白 0.3.12 · LUNE 0.3.12

- 家长控制将儿童账号、观看时间和内容设置分为独立页签，分别保存。时间表支持为每个儿童分配策略，分别设置周内、周末额度和每周可观看或禁播时段。规则可单独启停，重叠时禁播优先。
- 「智能选源」插件设置可控制并行准备与分段镜像。符合条件的 HLS 视频可在播放器的下载面板选择通过已验证的镜像并行下载分段。
- 「豆瓣资料加速」新增自动模式。当前线路发生临时故障时可切换到备用线路。片单按线路缓存并支持条件请求。
- 改进视频播放。分类页优先读取原片源的结构化详情，给慢片源留出更多起播时间。播放器会保留切换线路时的播放操作。首页焦点从常规分类选取影片。
- 数据库事务一并保存时间额度和播放时段。升级保留现有时间策略和已用时长，加密备份也包含播放时段。回退到 0.3.11 时，请使用升级前的数据库快照或加密备份。

- Parental controls give account details, viewing time and content settings their own tabs and save actions. Assign a policy to each child with separate weekday and weekend allowances and weekly viewing or blocked periods. Rules can be enabled individually, and blocked periods take priority.
- Smart Source settings expose parallel preparation and segment mirrors. Eligible HLS videos can use verified mirrors for parallel segment downloads from the player's download panel.
- Douban acceleration adds an automatic mode that switches routes after temporary failures. Lists are cached per route and support conditional requests.
- Video playback from a category opens structured details from the original source and gives slower sources more time to start. The player remembers a play request made while switching transports. The home spotlight draws titles from standard categories.
- Daily allowances and viewing schedules are saved in the same database transaction. The upgrade keeps existing policies and recorded watch time, and encrypted backups include viewing schedules. To return to 0.3.11, restore a database snapshot or encrypted backup taken before upgrading.

## 月白 0.3.11 · LUNE 0.3.11

- 家长可为每个孩子单独开启电影、剧集、动漫和短剧。儿童片库默认显示豆瓣电影。
- 每个孩子可收到自己的推荐搜索词，点一下即可搜索，再从结果中选择影片播放。
- 新增时间策略列表。每条策略可分别设置周内与周末的每日观看时长，再分配给儿童账号。已有每日额度会保留。
- 改进视频播放与分类翻页。分类卡片优先使用原片源打开视频，片源响应较慢时保留已确认的翻页范围。
- 全屏和网页全屏时收起片名，鼠标移到画面顶部时浮出标题。
- 豆瓣片单支持条件请求。回到首页或发现页时会检查过期列表，片单未变时无需重新下载。

Set movies, series, animation and short dramas individually for each child. The kids library opens with Douban movies by default. Children can tap their own suggested keywords to find and play a title.

Create time policies with separate daily allowances for weekdays and weekends, and assign them to individual children. Existing allowances carry over.

Video playback from a category starts with the source that supplied the title. Pagination keeps the available range as sources respond. Both fullscreen modes reveal the title when the pointer moves to the top of the player.

Douban lists support conditional requests. Returning to Home or Discover rechecks stale lists and reuses the response when it is current.

本次升级会迁移数据库。回到 0.3.10 时，请使用升级前的数据库快照或加密备份。

This upgrade migrates the database. To return to 0.3.10, restore a database snapshot or encrypted backup taken before upgrading.

## 月白 0.3.10 · LUNE 0.3.10

- 「资源搜索」默认关闭。在插件设置逐项选择磁力引擎。成人引擎要由当前账号确认已满 18 岁后才能选择。取消确认会清除已选的成人引擎。
- 新增 manko.fun、JavDB 和 Sukebei 磁力引擎。三者都需要年龄确认，也需要单独勾选。
- Dropbox 和 123 云盘可为同一个渠道添加多个账号。在「发现」切换渠道和账号，浏览目录并播放视频。首页显示可用渠道和账号数。
- 站长可启用「家长控制」，为孩子设置昵称、密码、每日观看时长和禁搜词。孩子选昵称和输密码后进入独立片库，可搜索、点播、收藏和查看观看历史。播放器显示剩余时长，暂停时停表。儿童片库过滤已标记的 18+ 片源和成人分类，儿童账号无法访问磁力搜索或插件管理。
- 修复订阅多个片源时的首页跳动。焦点海报和网格按配置中的源顺序排列，后台刷新不会因回包快慢重排卡片。
- 全站列表首次加载时显示与内容布局匹配的骨架。儿童片库、搜索、收藏和历史使用 Animal Island UI 的 Skeleton。刷新已有列表时保留内容。

Resource search is off by default. Choose magnet engines in the plugin settings. Each account must confirm its age before choosing adult engines, including the new manko.fun, JavDB and Sukebei adapters. Removing that confirmation clears the adult engine selection.

Connect multiple Dropbox or 123 Cloud Drive accounts. Discover shows one tab per available service and lets you switch accounts, browse folders and play video. The home page shows the available services and their account counts.

Site owners can enable Parental controls and manage child profiles, passwords, daily viewing limits, and blocked search terms. Children choose a display name, enter their password, and use a separate library with title search, playback, favorites, and watch history. The player shows remaining time and stops the timer when paused. Sources marked 18+ and explicit adult categories are filtered. Magnet search and plugin management are unavailable to child accounts.

The home library keeps its featured poster and card order stable when a large source subscription refreshes. Sources follow their configured order.

Lists show layout-matched skeletons while they first load and keep visible content during refreshes. The kids library, search, favorites and history use Animal Island UI's Skeleton component.

## 月白 0.3.0 · LUNE 0.3.0

- 统一片库、发现和收藏的海报网格。豆瓣推荐与续播架隐藏横向滚动条，保留触屏滑动和键盘翻页。浏览影片可在分类弹窗内搜索分类。
- 播放器提供网页全屏和原生全屏。片名区域更紧凑，底部播放工具可自动隐藏。
- 观看历史默认按本地日期显示时间线，可切换成列表。两个视图都支持续播和删除记录。
- 站点管理新增封禁、解封、密码重置和删除用户入口。影视订阅支持多个地址，按片源标识和规范化地址去重。任何订阅读取失败时保留已保存的配置。
- 磁力播放器可附加 HTTPS Tracker 列表，默认使用 `https://cf.trackerslist.com/best.txt`。
- 懒猫版保留 OIDC，用户点击「使用懒猫微服登录」后开始授权。

The library, discovery and favorites share a responsive poster grid. Douban and Continue Watching shelves support touch scrolling and keyboard navigation without a visible horizontal scrollbar. The video catalogue includes a searchable category picker. The player has separate web and native fullscreen controls and an optional auto-hide toolbar. Watch history offers a timeline and list, with resume and removal actions in both. Site administrators can maintain member accounts, and owners can merge multiple subscriptions with duplicate sources removed. The magnet player can add UDP trackers from an HTTPS list. LazyCat sign-in starts when the user selects **Continue with LazyCat**.

## 月白 0.2.0 · LUNE 0.2.0

- 片库按影片汇总来源，支持跨源续播、豆瓣分类和按账号启停插件。局域网片库支持 SMB、WebDAV 和挂载目录。
- 资源搜索可直接打开磁力播放器或投递到 qBittorrent。只有一个下载目标时直接提交，多个目标时先选实例。
- 支持加密备份到 WebDAV 或 S3 并从远端归档恢复。新增账户资料、OIDC 绑定和密码登录入口。

Movie results group available sources and preserve playback position when switching. Enable the NAS library for SMB, WebDAV and mounted folders. Resource search can open a magnet in the player or send it to an authorized qBittorrent instance. Site owners can schedule encrypted WebDAV or S3 backups and restore individual archives. Members can link an OIDC identity after signing in with a password.

### 目录缓存

懒猫包的 Apache Kvrocks 2.17.0 参数已通过单活复测。请为每个 SQL 主库运行一个活动 Lune 进程。若两个活动进程共用同一主库和 Kvrocks，在一个进程清理目录缓存后，另一个仍可能用本地内存中的旧片库、搜索和直播结果响应请求。测试中，重启该进程后，三类请求均按新代号回源。[数据契约](DATA.md#目录缓存的单活边界)

Run one active LUNE server per SQL database. Redis, Valkey and Apache Kvrocks are interchangeable cache backends. Each server keeps its own in-memory cache until expiry or restart. Download the matching Linux archive, verify it against `SHA256SUMS`, and keep `lune-qbittorrent` next to `lune` for remote downloads.
