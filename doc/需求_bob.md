* 配置使用100026001004, 配置文件改成config.yaml文件, 使用rust+gpui写一个带洁面的桌面工具. 我可以输入token, 获取场地列表, 选场地, 设置时间, 下单. UI布局你来设计, 其实就是一个模拟场地预定的工具.
  
cd venue_gui
export PATH="$HOME/.cargo/bin:$PATH"
cargo run --release

---
修改下:
整体流程要按顺序来:
第一步: 输入token, 点击“获取场地列表”. 要确认可用并有正确返回. 
第二步: 上一步有正确返回后才可用, 填充列表. 不能全选, 只能单选. 
第三步: 选好场地才能设置订单信息, 包括时间, 人数, 等.
第四步: 确认订单信息, 点击“下单”. 要弹窗写入对应的下单信息, 确认后, 才会提交.

修改UI布局从上到下每一步写清楚. 使用: Courier New 字体, 字体大小 14px, 字体颜色 #333333, 背景颜色 #F5F5F5
应该只能下预定的单, 也就是未来时间. 确认下, 订单信息错的应该提示用户.

---

cd /Volumes/Bob1T/code/mskj/bob-test/tools/rust-bobby/venue_gui
cargo run

修改场地列表展示: 改成一行4个场地排布, 每个cell画个球场, 名字写到上面
是否没有获取到金额? 现在每个场地都是0, 需要根据接口获取到正确的金额.
加强日志: 每个模拟下单的流程要记录, 整个流程应该写到调试区域显示. 错误要显示明显. 

东莞市滨江体育公园

逻辑错了, 我们要做的是提前做计划任务, 场地12点之前还没有放出来. 
获取场地信息后应该所有场地可选, 我选定了场地对应时间后, 应该在我下单时间到了之后马上下单. 
这里是12:00:00开始马上开始下单. 

---

# 下单接口与提交数据（核对用）

> 下面所有内容都是按当前 `venue_gui` 实现逐字段整理出来的，供人工核对。
> **统一示例：2026-12-18（下单当天）11:59:50 开抢 → 预订 2026-12-21 20:00-22:00 的 1 号场、2 号场**，
> 半小时单价按 25 元举例（真实价格来自 `/list`）。

## 一、两个接口

`base_url` = `https://api3.dongxinwl.cn/api-app/book/field`（config.yaml）

### 1) POST `/list` —— 获取场地列表

请求头（公共头，共 11 项，token 原样带上 `Bearer ` 前缀）：

| header | 值 |
| --- | --- |
| authorization | 用户填的 token（含 `Bearer `） |
| user-agent | 微信 PC 版 UA 串 |
| accept | `application/json, text/plain, */*` |
| content-type | `application/json` |
| origin | `https://mp-sport.dongxinwl.cn` |
| sec-fetch-site | `same-site` |
| sec-fetch-mode | `cors` |
| sec-fetch-dest | `empty` |
| referer | `https://mp-sport.dongxinwl.cn/` |
| accept-language | `zh-CN,zh;q=0.9` |
| priority | `u=1, i` |

请求体（**明文，不加密**）：

```json
{
  "stId": "100026001004",
  "scheduleDate": "2026-12-21",
  "projectId": "1"
}
```

响应体（加密）：

```json
{ "enKey": "<RSA 密文>", "enData": "<AES 密文>" }
```

解密链路：`RSA_PKCS1v15_解密(enKey) → 32 位 AES 密钥`，再 `AES-ECB+PKCS7_解密(enData) → 业务 JSON`。
业务 JSON 结构：

```json
{
  "fieldList": [
    {
      "fieldId": "100026001004001",
      "fieldName": "1号场",
      "timeList": [
        { "startTime": "07:00", "endTime": "07:30", "price": "25", "fieldStatus": 1 },
        { "startTime": "07:30", "endTime": "08:00", "price": "25", "fieldStatus": 2 }
      ]
    }
  ]
}
```

用到的字段：

| 字段 | 用途 |
| --- | --- |
| `fieldList[].fieldId` | 下单 bookList 的 fieldId、拼 uuid |
| `fieldList[].fieldName` | 界面显示、下单 bookList 的 fieldName |
| `fieldList[].timeList[].startTime` / `endTime` | 逐半小时时段 |
| `fieldList[].timeList[].price` | 逐半小时单价（字符串，如 `"25"`） |
| `fieldList[].timeList[].fieldStatus` | 1=可订，其余（2）=已被预定。**当前仅用于展示，不参与"能不能选"的判断** |

放号前（12-18 11:59 取 12-21 的场）接口可能不给 `timeList`，此时场地代表价回退为 config.yaml 的 `booking.price`。

### 2) POST `/submitPay` —— 下单

请求头：公共 11 项 + 额外一个

| header | 值 |
| --- | --- |
| enkey | `Base64( RSA_PKCS1v15_加密(本次随机生成的 32 位 AES 密钥) )` |

请求体（**加密后只有一个 data 字段**）：

```json
{ "data": "<Base64( AES-256-ECB + PKCS7( 下面第二节那段明文 JSON ) )>" }
```

响应判定（按顺序）：

1. HTTP 非 2xx → `Failed`（日志红色）
2. 正文包含「已被预定」→ `AlreadyBooked`（日志黄色）
3. 否则 `{"enKey":…,"enData":…}` 能解出业务 JSON → `Success`（日志绿色）
4. 解不出来 → `Failed`

## 二、加密前的业务数据（可打印核对）

**1 号场**一次提交的明文（20:00-22:00 共 4 个半小时，25 元/半小时，合计 100 元）：

```json
{
  "stId": "100026001004",
  "projectId": "1",
  "bookDate": "2026-12-21",
  "bookList": [ /* 4 项，见下 */ ],
  "traceId": "32 位随机串（字符集 ABCDEFGHJKMNPQRSTWXYZabcdefhijkmnprstwxyz2345678）",
  "originalAmount": 100,
  "roleDiscountAmount": 0,
  "cardDiscountAmount": 0,
  "couponDiscountAmount": 0,
  "totalAmount": 100,
  "needCash": 100,
  "cardList": [],
  "cash": { "payid": "4", "amount": 100 }
}
```

`bookList` 第 1 项（20:00-20:30）：

```json
{
  "rowspan": 1,
  "startTime": "20:00",
  "endTime": "20:30",
  "price": "25",
  "fieldStatus": 1,
  "uuid": "MTAwMDI2MDAxMDA0MDAxXzIwOjAwXzIwOjMw",
  "fieldId": "100026001004001",
  "fieldName": "1号场",
  "selected": false,
  "rowsIndex": 26,
  "columnsIndex": 0,
  "batchId": "<UUIDv4，本次提交的 4 项共用同一个>"
}
```

每个字段的取值来源：

| 字段 | 取值 |
| --- | --- |
| `rowspan` | 固定 `1` |
| `startTime` / `endTime` | 选中半小时的起止时间，`HH:MM` |
| `price` | **字符串**，取该场地该行的真实单价；该行无有效价（0/越界）时回退场地代表价 |
| `fieldStatus` | 固定 `1`（不管 `/list` 里查到的是什么） |
| `uuid` | `Base64("{fieldId}_{startTime}_{endTime}")` |
| `fieldId` / `fieldName` | `/list` 返回值原样 |
| `selected` | 固定 `false` |
| `rowsIndex` | `(开始时间 - 07:00) ÷ 30 分钟`（时间轴起点由 `base_hour: 7` 决定） |
| `columnsIndex` | 该场地在 `fieldList` 里的下标（0 起）：1 号场 = 0，2 号场 = 1 |
| `batchId` | `UUIDv4`，一次提交内所有时段共用 |

金额规则：`total = Σ 每个选中时段的 price`。

- `total != 0` → 走上面的**现金分支**（带 `traceId` 和 `cash`）
- `total == 0` → **免费分支**：不写 `traceId`、不写 `cash`，其余金额字段全为 `0`，`cardList` 为 `[]`

## 三、12-21 20:00-22:00 两个场地的完整示例

时间轴 07:00–22:00、半小时一行，`rowsIndex` 对照：

| 时间 | rowsIndex |
| --- | --- |
| 20:00-20:30 | 26 |
| 20:30-21:00 | 27 |
| 21:00-21:30 | 28 |
| 21:30-22:00 | 29 |

4 个时段的 `uuid`（fieldId 按 1 号场 `100026001004001`、2 号场 `100026001004002` 举例）：

| 时段 | 1 号场 uuid | 2 号场 uuid |
| --- | --- | --- |
| 20:00-20:30 | MTAwMDI2MDAxMDA0MDAxXzIwOjAwXzIwOjMw | MTAwMDI2MDAxMDA0MDAyXzIwOjAwXzIwOjMw |
| 20:30-21:00 | MTAwMDI2MDAxMDA0MDAxXzIwOjMwXzIxOjAw | MTAwMDI2MDAxMDA0MDAyXzIwOjMwXzIxOjAw |
| 21:00-21:30 | MTAwMDI2MDAxMDA0MDAxXzIxOjAwXzIxOjMw | MTAwMDI2MDAxMDA0MDAyXzIxOjAwXzIxOjMw |
| 21:30-22:00 | MTAwMDI2MDAxMDA0MDAxXzIxOjMwXzIyOjAw | MTAwMDI2MDAxMDA0MDAyXzIxOjMwXzIyOjAw |

**注意：一次只能选一块场地**（点第二块场地会重置当前选择），所以 1、2 号场要各点一次「下单」，即两个独立请求：

- 请求 A：`columnsIndex=0`、`fieldId=100026001004001`、4 个时段 rowsIndex 26/27/28/29、`totalAmount=100`
- 请求 B：`columnsIndex=1`、`fieldId=100026001004002`、同样 4 个时段、`totalAmount=100`

## 四、调用时序（计划任务）

1. 启动：日期下拉默认 = 当天 + `days_ahead(3)` = **2026-12-21**；下单时间默认 = 当天 **11:59:50**；最大轮数 **100**；间隔 **0.5 秒**
2. 填 token → 点「获取场地列表」→ 后台线程发 `/list`（放号前也能取）
3. 点格子选 20:00→21:30 这 4 格 → 摘要显示 `20:00 - 22:00` → 此时选中的是 1 号场（列 0）
4. 点「下单」→ 弹窗列出场地/日期/时间/人数/费用/下单时间/最大轮数 → 「确认下单」
5. 确认后进入后台线程：
   - `wait_until(11:59:50)`：每最多 200ms 查一次剩余时间，日志按分钟记「剩余等待 x.x 分钟」，最后 20ms 改成自旋，尽量卡在整点
   - 到点 → `run_booking`：**第 1 轮立即** POST `/submitPay`；每轮给每个场地开一个线程（不 join，发完就走），场地之间 `sleep 0.5s`
   - 任一线程成功 → 立刻停止；否则继续下一轮
6. 每轮结果回传界面：绿色「预定成功」/ 黄色「已被预定」/ 红色「请求出错」，每条都附 `｜ 请求参数：场地… 日期… 列… 单价… 时段…[行N]` 便于对照
7. 100 轮用尽仍失败 → 日志「已完成全部 100 轮，仍未预定成功」

耗时 = 轮数 × 场地数 × 间隔，1 个场地约 50 秒。

## 五、加解密参数

| 项 | 参数 |
| --- | --- |
| RSA | PKCS#1 v1.5；密钥为 Base64（公钥 X.509 SPKI、私钥 PKCS#8，均不带 PEM 头尾） |
| 请求 RSA 公钥 | `client.rs` 里的 `PUBLIC_KEY`（硬编码，加密 AES 密钥） |
| 响应 RSA 私钥 | `client.rs` 里的 `PRIVATE_KEY`（硬编码，解密 enKey） |
| AES | ECB 模式 + PKCS7 填充；密钥 = 每次请求随机生成的 32 位字符串（字符集去掉易混淆字符） |
| 编码 | 密文统一 Base64 |

## 六、提交前的前置校验（界面侧，不通过不发请求）

- 日期格式 `YYYY-MM-DD`；起止时间 `HH:MM` 且必须是整点/半点
- 开始时间必须早于结束时间，且不早于营业起始 07:00
- **只能订未来时间**：日期 + 开始时间必须晚于当前时刻
- 人数必须 1~99（**仅界面展示，不提交给接口**）
- 最大轮数必须 ≥ 1
- 点选限制：同一场地、时间必须连续，取消后若出现空洞则整体清空

## 七、请你确认的几点

1. **1、2 号场要分两次下单**。接口的 `bookList` 本身支持混排多场地，只是界面限制了单选；要不要改成一次提交多块场地？
2. `fieldStatus` 固定填 `1`（即使 `/list` 查到是 2）——放号后重试时这样发是否正确？
3. `selected` 固定 `false`、`rowspan` 固定 `1`，是否与小程序实际请求一致？
4. 人数 `people` 不进接口，只用于界面显示。
5. 放号前 `timeList` 缺失时 `price` 会回退成 config.yaml 的 `booking.price`（当前是 0），此时总价 0 → 走免费分支。若 12 点前就该知道真实价格，需要确认 `/list` 那个时点到底返回什么。 


### 20261217
* 在py_auto_bill/ 目录下, 开发一个自动下单的python程序, uv管理, 实现以下功能:
  * 运行读取配置文件config.yaml
  * 根据配置的信息调用下单接口自动定场, 成功下单后立即停止并打印成功信息. 全部执行完没有成功也打印失败信息.
  * 根据刚才需求里整理的下单参数, 实现自动下单的功能.
  * config.yaml 文件里有以下几个参数:
    * 用户的token: 每次启动前用户输入配置token.
    * 下单的url接口地址: 文档里已经总结直接填入.
    * 场馆的id: 现在已经有, 你直接用. 
    * 最大轮数: 默认100轮
    * 下单间隔: 0.2-0.8, 标识在这里随机一个值.
    * 下单开始时间: 11:59:55, 提前开始避免时间和系统不一致. 
    * 下单的日期: +3天, 因为当天12点开始才能下单3天后的场地.
    * 下单时段: 20:00-22:00, 默认这2小时.
    * 下单场地: 1,2,3,4,5,6,7, 默认 7个场地.
  
cd py_auto_bill
uv run python main.py 