# Scrum 指南(2020 年 11 月版)· 中文详解

> **来源与许可**
>
> 本文基于 Ken Schwaber 与 Jeff Sutherland 发布的 *The 2020 Scrum Guide™*(英文原版,
> <https://scrumguides.org>)整理和翻译,并在正文之后附加了说明性附录。
> 本文**不是**官方中文译本;如有出入,以英文原版为准。
>
> 原文 © 2020 Ken Schwaber and Jeff Sutherland,以
> [知识共享 署名-相同方式共享 4.0 国际许可协议(CC BY-SA 4.0)](https://creativecommons.org/licenses/by-sa/4.0/legalcode)
> 发布。本文作为衍生作品,同样以 **CC BY-SA 4.0** 发布,不受本仓库代码许可证约束。
>
> 阅读约定:第 1–8 章对应 Scrum 指南正文;**附录 A–E 是补充说明**,不属于 Scrum 指南本身。

## 目录

1. [Scrum 指南的目的](#1-scrum-指南的目的)
2. [Scrum 的定义](#2-scrum-的定义)
3. [Scrum 理论](#3-scrum-理论)
4. [Scrum 价值观](#4-scrum-价值观)
5. [Scrum 团队](#5-scrum-团队)
6. [Scrum 事件](#6-scrum-事件)
7. [Scrum 工件](#7-scrum-工件)
8. [结语](#8-结语)
- [附录 A:速查表](#附录-a速查表)
- [附录 B:相对 2017 版的主要变化](#附录-b相对-2017-版的主要变化)
- [附录 C:常见误解](#附录-c常见误解)
- [附录 D:术语对照](#附录-d术语对照)
- [附录 E:与 herdr-scrum 的对应关系](#附录-e与-herdr-scrum-的对应关系)

---

## 1. Scrum 指南的目的

Scrum 由 Ken Schwaber 和 Jeff Sutherland 于 20 世纪 90 年代初提出。Scrum 指南是他们对 Scrum
的权威定义,用以帮助全世界的人们理解 Scrum。两位作者对指南中的内容负责并持续维护。

指南包含 Scrum 的定义。该定义的每个要素——**职责(accountabilities)、事件(events)、工件
(artifacts)以及将它们联系在一起的规则**——都是为实现 Scrum 的整体价值和成果而存在的,
对它们的任何改动都会掩盖问题、限制甚至抵消 Scrum 的收益。

Scrum 在全球范围内被越来越多地使用,适用的领域早已超出软件开发,实际上涵盖了几乎所有
复杂工作。因此,指南刻意使用较通用的语言:「开发者(Developers)」不排除任何人,指的是
所有为创造价值做出贡献的人,而不只是程序员。

在 Scrum 框架之内,可以使用各种过程、技术和方法。Scrum 将既有的实践包裹其中,或让它们变得
不再必要;Scrum 会让当前管理方式、环境与工作技术的相对效能变得**透明可见**,以便加以改进。

## 2. Scrum 的定义

**Scrum 是一个轻量级框架,通过为复杂问题提供适应性的解决方案,帮助个人、团队和组织创造价值。**

简而言之,Scrum 需要一位 Scrum Master 来营造一个环境,使得:

1. Product Owner 将解决一个复杂问题所需的工作排序后放入 Product Backlog;
2. Scrum 团队在一个 Sprint 中,把选出的一部分工作转化为一个有价值的 Increment;
3. Scrum 团队与利益相关者一起检视结果,并为下一个 Sprint 做出调整;
4. 重复以上过程。

Scrum 很简单。照原样尝试它,再判断它的理念和价值观是否能帮助你创造价值。Scrum 框架**有意
不完整**:它只定义了实施 Scrum 理论所需的部分。Scrum 建立在使用者的集体智慧之上;Scrum
的规则并不提供详细的操作指令,而是用来**引导**他们之间的关系和互动。

Scrum 框架中可以运用各种过程、技术和方法。

## 3. Scrum 理论

Scrum 建立在**经验主义(empiricism)**和**精益思维(lean thinking)**之上:

- **经验主义**主张知识来源于经验,并基于观察到的事物做决策;
- **精益思维**减少浪费,专注于本质。

Scrum 采用**迭代、增量**的方式来优化可预测性并控制风险。Scrum 让一群共同拥有完成工作所需的
全部技能和专长的人参与进来,并在需要时分享或获取这些技能。

Scrum 将四个用于检视与适应的正式事件组合在一个容器事件——**Sprint**——之中。这些事件之所以
有效,是因为它们实践了 Scrum 的三大经验支柱:**透明、检视、适应**。

### 3.1 透明(Transparency)

涌现出来的过程和工作必须对**执行工作的人**和**接收工作的人**都是可见的。在 Scrum 中,重要
决策基于三个正式工件的感知状态。透明度低的工件会导致降低价值、增加风险的决策。

透明使检视成为可能。**没有透明的检视会产生误导和浪费。**

### 3.2 检视(Inspection)

Scrum 工件以及朝着既定目标的进展,必须被**频繁且勤勉地**检视,以发现潜在的不良偏差或问题。
为了帮助检视,Scrum 以五个事件的形式提供了节奏。

检视使适应成为可能。**没有适应的检视被认为是毫无意义的。**Scrum 事件被设计用来激发变化。

### 3.3 适应(Adaptation)

如果某个过程的任何方面偏离了可接受的范围,或者最终产品不可接受,那么所应用的过程或正在
生产的材料就必须被调整。调整必须**尽快**进行,以最大限度地减少进一步的偏差。

当参与者没有被赋权或不能自我管理时,适应会变得更加困难。Scrum 团队应当在通过检视学到
任何新东西的那一刻就做出适应。

## 4. Scrum 价值观

Scrum 能否成功使用,取决于人们是否越来越熟练地践行五项价值观:

| 价值观 | 含义 |
|---|---|
| **承诺(Commitment)** | Scrum 团队承诺实现其目标,并相互支持 |
| **专注(Focus)** | 首要关注 Sprint 的工作,以便朝着这些目标取得尽可能好的进展 |
| **开放(Openness)** | Scrum 团队及其利益相关者对工作和挑战保持开放 |
| **尊重(Respect)** | Scrum 团队成员相互尊重,视彼此为有能力、独立的人,并因此受到共事者的尊重 |
| **勇气(Courage)** | Scrum 团队成员有勇气做正确的事,勇于处理棘手的问题 |

这些价值观为 Scrum 团队的工作、行动和行为指明方向。团队做出的决策、采取的步骤以及使用
Scrum 的方式,都应当**强化**而非削弱或破坏这些价值观。Scrum 团队成员在使用 Scrum 事件和
工件的过程中学习并探索这些价值观。

当 Scrum 团队和与之共事的人体现出这些价值观时,透明、检视、适应这三大经验支柱就会**变得
鲜活**,从而建立起信任。

## 5. Scrum 团队

Scrum 的基本单位是一个小型团队——**Scrum 团队**。它由**一位 Scrum Master、一位 Product
Owner 以及若干 Developers** 组成。在 Scrum 团队内部**没有子团队,也没有层级**。这是一个由
专业人士组成、在同一时间专注于**一个目标——Product Goal**——的内聚单元。

Scrum 团队是:

- **跨职能的(cross-functional)**:成员具备在每个 Sprint 中创造价值所需的全部技能;
- **自我管理的(self-managing)**:团队在内部决定由谁、做什么、怎么做。

Scrum 团队要**足够小**以保持敏捷,又要**足够大**以在一个 Sprint 内完成有意义的工作,通常
**不超过 10 人**。一般来说,小团队沟通更好、生产效率更高。如果 Scrum 团队变得过大,应考虑
将其重组为多个内聚的 Scrum 团队,每个团队都专注于**同一个产品**。因此,它们应共享同一个
Product Goal、同一个 Product Backlog 和同一个 Product Owner。

Scrum 团队负责所有与产品相关的活动:与利益相关者协作、验证、维护、运营、实验、研发,以及
任何其他可能需要的工作。组织构建并赋权团队来管理自己的工作。以可持续的步调在 Sprint 中
工作,可以提升团队的专注度和一致性。

**整个 Scrum 团队**对在每个 Sprint 中创造有价值、有用的 Increment 负责。Scrum 定义了 Scrum
团队内的三种具体职责:Developers、Product Owner 和 Scrum Master。

### 5.1 Developers(开发者)

Developers 是 Scrum 团队中**承诺在每个 Sprint 中创造可用 Increment 任意方面**的人。

Developers 所需的具体技能通常很广泛,并且会随工作领域而变化。但 Developers 始终负责:

- 为 Sprint 制定计划,即 **Sprint Backlog**;
- 通过遵守 **Definition of Done** 来逐步注入质量;
- 每天朝着 **Sprint Goal** 调整他们的计划;
- 作为专业人士相互问责。

### 5.2 Product Owner(产品负责人)

Product Owner 负责**最大化 Scrum 团队工作所产生的产品价值**。在不同的组织、Scrum 团队和
个人之间,如何做到这一点可能差异很大。

Product Owner 还负责有效的 **Product Backlog 管理**,包括:

- 制定并明确传达 **Product Goal**;
- 创建并清晰传达 Product Backlog 条目;
- 对 Product Backlog 条目进行**排序**;
- 确保 Product Backlog 是透明的、可见的、被理解的。

上述工作可以由 Product Owner 亲自完成,也可以委托他人完成,但无论如何,**Product Owner 始终
是最终负责人**。

为了让 Product Owner 取得成功,整个组织必须**尊重他们的决定**。这些决定体现在 Product
Backlog 的内容和顺序中,并通过 Sprint Review 中可检视的 Increment 体现出来。

Product Owner 是**一个人,而不是一个委员会**。Product Owner 可以在 Product Backlog 中代表
众多利益相关者的需求。想要改变 Product Backlog 的人,可以尝试说服 Product Owner。

### 5.3 Scrum Master

Scrum Master 负责**按照 Scrum 指南的定义建立 Scrum**。他们通过帮助 Scrum 团队和组织中的
每个人理解 Scrum 理论与实践来做到这一点。

Scrum Master 对 **Scrum 团队的效能**负责。他们通过让 Scrum 团队在 Scrum 框架内改进实践来
做到这一点。

Scrum Master 是**服务于 Scrum 团队和更大组织的真正的领导者**。

**Scrum Master 以多种方式服务于 Scrum 团队:**

- 指导团队成员进行自我管理和跨职能工作;
- 帮助 Scrum 团队专注于创造满足 Definition of Done 的高价值 Increment;
- 促使阻碍 Scrum 团队进展的障碍被移除;
- 确保所有 Scrum 事件都发生,并且是积极的、富有成效的、保持在时间盒之内。

**Scrum Master 以多种方式服务于 Product Owner:**

- 帮助寻找有效定义 Product Goal 和管理 Product Backlog 的技术;
- 帮助 Scrum 团队理解为什么需要清晰简洁的 Product Backlog 条目;
- 帮助在复杂环境中建立经验性的产品规划;
- 在被请求或需要时,促进利益相关者之间的协作。

**Scrum Master 以多种方式服务于组织:**

- 在组织采用 Scrum 的过程中进行引领、培训和指导;
- 在组织内规划并建议 Scrum 的实施方式;
- 帮助员工和利益相关者理解并实施针对复杂工作的经验主义方法;
- 消除利益相关者与 Scrum 团队之间的隔阂。

## 6. Scrum 事件

**Sprint 是容纳所有其他事件的容器。**Scrum 中的每个事件都是检视和适应 Scrum 工件的正式机会。
这些事件专门设计用来提供所需的透明度。如果不按规定执行任何事件,就会**失去检视和适应的
机会**。Scrum 中使用事件来创造规律性,并尽量减少 Scrum 之外的会议需求。

最理想的情况是,所有事件都在**相同的时间和地点**举行,以降低复杂性。

### 6.1 Sprint(冲刺)

Sprint 是 Scrum 的心跳,想法在其中被转化为价值。

- Sprint 是**固定长度**的事件,时长**一个月或更短**,以创造一致性;
- 上一个 Sprint 结束后,**下一个 Sprint 立即开始**;
- 实现 Product Goal 所需的所有工作,包括 Sprint Planning、Daily Scrum、Sprint Review 和
  Sprint Retrospective,都在 Sprint 之内进行。

**在 Sprint 期间:**

- 不做任何会危及 Sprint Goal 的变更;
- 质量不降低;
- 根据需要对 Product Backlog 进行细化(refine);
- 随着了解的深入,可以与 Product Owner 澄清和重新协商范围。

Sprint 通过确保至少每个日历月对朝向 Product Goal 的进展进行一次检视和适应,来实现可预测性。
当 Sprint 的周期过长时,Sprint Goal 可能会失效,复杂性可能会上升,风险也可能会增加。
较短的 Sprint 可以带来更多的学习周期,并把成本和投入的风险限制在更短的时间范围内。
**每个 Sprint 都可以被视为一个短期项目。**

存在多种预测进展的实践,如燃尽图(burn-down)、燃起图(burn-up)或累积流图(cumulative
flow)。虽然它们被证明是有用的,但**不能取代经验主义的重要性**。在复杂环境中,将要发生的
事情是未知的。只有已经发生的事情才能用于前瞻性的决策。

**取消 Sprint**:如果 Sprint Goal 变得过时,Sprint 可以被取消。**只有 Product Owner 有权
取消 Sprint。**

### 6.2 Sprint Planning(冲刺计划)

Sprint Planning 通过规划本 Sprint 要执行的工作来**启动 Sprint**。这个计划由整个 Scrum 团队
协作创建。

Product Owner 确保参会者准备好讨论最重要的 Product Backlog 条目,以及它们如何对应到
Product Goal。Scrum 团队也可以邀请其他人参加 Sprint Planning 来提供建议。

Sprint Planning 讨论以下三个议题:

#### 议题一:为什么这个 Sprint 有价值?(Why)

Product Owner 提出本 Sprint 中产品可以如何增加价值和效用。随后整个 Scrum 团队协作定义一个
**Sprint Goal**,用来向利益相关者传达为什么这个 Sprint 是有价值的。Sprint Goal 必须在
Sprint Planning 结束前最终确定。

#### 议题二:这个 Sprint 能完成什么?(What)

通过与 Product Owner 讨论,Developers 从 Product Backlog 中选择条目纳入当前 Sprint。
Scrum 团队可以在此过程中细化这些条目,从而加深理解和信心。

选择在一个 Sprint 中可以完成多少工作可能很有挑战性。然而,Developers 对**自己过去的表现、
即将到来的产能以及 Definition of Done** 了解得越多,他们对 Sprint 预测的信心就越高。

#### 议题三:如何完成所选的工作?(How)

对于每个选定的 Product Backlog 条目,Developers 规划创造一个满足 Definition of Done 的
Increment 所需的工作。这通常通过把 Product Backlog 条目分解为**一天或更短**的较小工作项来
完成。如何做到这一点**由 Developers 全权决定**,没有人告诉他们如何把 Product Backlog 条目
转化为价值的 Increment。

**Sprint Goal、为本 Sprint 选择的 Product Backlog 条目,再加上交付它们的计划,合起来称为
Sprint Backlog。**

**时间盒**:对于一个月的 Sprint,Sprint Planning 最多 **8 小时**;Sprint 越短,该事件通常
越短。

### 6.3 Daily Scrum(每日站会)

Daily Scrum 的目的是**检视朝向 Sprint Goal 的进展**,并在必要时调整 Sprint Backlog,调整
接下来计划的工作。

- Daily Scrum 是为 Scrum 团队的 **Developers** 举行的 **15 分钟**事件;
- 为降低复杂性,它在 Sprint 的每个工作日于**相同的时间和地点**举行;
- 如果 Product Owner 或 Scrum Master 正在积极处理 Sprint Backlog 中的条目,他们以
  Developers 的身份参加。

Developers 可以选择任何他们想要的结构和技术,**只要 Daily Scrum 专注于朝向 Sprint Goal 的
进展,并为下一天的工作产生一个可执行的计划**。这样可以形成专注并改善自我管理。

Daily Scrum 能够改善沟通、识别障碍、促进快速决策,从而消除其他会议的需要。

Daily Scrum **不是** Developers 唯一可以调整计划的时间。他们经常在一天中开会,对 Sprint
其余工作的调整或重新规划进行更详细的讨论。

### 6.4 Sprint Review(冲刺评审)

Sprint Review 的目的是**检视 Sprint 的成果并确定未来的调整**。

- Scrum 团队向关键利益相关者展示他们的工作成果,并讨论朝向 Product Goal 的进展;
- 在活动中,Scrum 团队和利益相关者回顾 Sprint 中完成了什么,以及其所处环境发生了什么变化;
- 根据这些信息,参与者协作决定下一步要做什么;
- Product Backlog 也可能会被调整以满足新的机会。

Sprint Review 是一个**工作会议**,Scrum 团队应**避免将其局限于一场演示**。

Sprint Review 是 Sprint 的**倒数第二个**事件。**时间盒**:对于一个月的 Sprint,最多
**4 小时**;Sprint 越短,该事件通常越短。

### 6.5 Sprint Retrospective(冲刺回顾)

Sprint Retrospective 的目的是**规划提高质量和效能的方法**。

Scrum 团队检视上一个 Sprint 在**个人、互动、过程、工具以及 Definition of Done** 方面进行得
如何。被检视的要素通常因工作领域而异。导致团队走偏的假设会被识别出来,并探究其根源。
Scrum 团队讨论 Sprint 期间哪些进展顺利、遇到了哪些问题,以及这些问题是如何解决(或没有
解决)的。

Scrum 团队识别出最有助于提高其效能的变更。**最具影响力的改进应尽快处理**,甚至可以被添加到
下一个 Sprint 的 Sprint Backlog 中。

Sprint Retrospective **结束 Sprint**。**时间盒**:对于一个月的 Sprint,最多 **3 小时**;
Sprint 越短,该事件通常越短。

## 7. Scrum 工件

Scrum 的工件代表**工作或价值**。它们旨在最大限度地提高关键信息的透明度,因此每个检视它们的
人都有相同的适应基础。

**每个工件都包含一个承诺(commitment)**,以确保它提供的信息能够增强透明度和专注度,并据此
衡量进展:

| 工件 | 承诺 |
|---|---|
| Product Backlog | **Product Goal**(产品目标) |
| Sprint Backlog | **Sprint Goal**(冲刺目标) |
| Increment | **Definition of Done**(完成的定义) |

这些承诺的存在是为了强化经验主义和 Scrum 价值观,服务于 Scrum 团队及其利益相关者。

### 7.1 Product Backlog(产品待办列表)

Product Backlog 是一个**涌现的、有序的**列表,列出改进产品所需的内容。它是 Scrum 团队所
承担工作的**唯一来源**。

能够在一个 Sprint 内由 Scrum 团队完成(Done)的 Product Backlog 条目,被认为在 Sprint
Planning 事件中**已准备好被选择**。它们通常在经过细化活动后获得这种透明度。

**Product Backlog 细化(refinement)**是将 Product Backlog 条目分解并进一步定义为更小、更
精确条目的行为。这是一项**持续进行**的活动,用来补充描述、顺序和规模等细节。条目的属性通常
随工作领域而变化。

**将要做这项工作的 Developers 负责估算规模。**Product Owner 可以通过帮助 Developers 理解和
选择权衡来影响他们。

#### 承诺:Product Goal

Product Goal 描述了产品的**未来状态**,可以作为 Scrum 团队制定计划的目标。Product Goal
存在于 Product Backlog 中,Product Backlog 的其余部分涌现出来,用以定义「做什么」来实现
Product Goal。

> 产品是传递价值的载体。它有清晰的边界、已知的利益相关者、定义明确的用户或客户。产品可以是
> 一项服务、一个实体产品,或者更抽象的东西。

Product Goal 是 Scrum 团队的**长期目标**。在接手下一个目标之前,他们必须先**实现(或放弃)**
当前这个目标。

### 7.2 Sprint Backlog(冲刺待办列表)

Sprint Backlog 由三部分组成:

- **Sprint Goal**(为什么);
- 为本 Sprint 选择的 **Product Backlog 条目**(做什么);
- 交付 Increment 的**可执行计划**(怎么做)。

Sprint Backlog 是**由 Developers 制定、为 Developers 服务**的计划。它是 Developers 在
Sprint 中计划完成的工作的高度可见的实时图景,用于实现 Sprint Goal。因此,Sprint Backlog
会随着了解的深入在整个 Sprint 中不断更新。它应当有足够的细节,使 Developers 可以在
Daily Scrum 中检视他们的进展。

#### 承诺:Sprint Goal

Sprint Goal 是 Sprint 的**唯一目标**。尽管 Sprint Goal 是 Developers 做出的承诺,但它在
实现目标所需的具体工作上提供了**灵活性**。Sprint Goal 还创造了一致性和专注度,鼓励
Scrum 团队协同工作,而不是各自为战。

Sprint Goal 在 Sprint Planning 事件中创建,然后被添加到 Sprint Backlog 中。在 Developers
工作的过程中,他们始终牢记 Sprint Goal。如果工作结果与预期不同,他们与 Product Owner 协作,
**在不影响 Sprint Goal 的前提下**协商 Sprint Backlog 在本 Sprint 内的范围。

### 7.3 Increment(增量)

Increment 是朝向 Product Goal 的一块**具体的垫脚石**。

- 每个 Increment 都**叠加**在之前所有的 Increment 之上,并经过彻底验证,确保所有 Increment
  能够协同工作;
- 为了提供价值,Increment 必须是**可用的**;
- 在一个 Sprint 中**可以创造多个 Increment**。这些 Increment 的总和在 Sprint Review 中
  展示,从而支持经验主义;
- 但 Increment **可以在 Sprint 结束之前交付**给利益相关者。**Sprint Review 绝不应被视为
  释放价值的关卡。**

**工作只有在满足 Definition of Done 之后,才能被视为 Increment 的一部分。**

#### 承诺:Definition of Done

Definition of Done 是对 Increment **达到产品所要求的质量标准时的状态**的正式描述。

- 当一个 Product Backlog 条目满足 Definition of Done 的那一刻,**一个 Increment 就诞生了**;
- Definition of Done 为每个人提供了对「哪些工作作为 Increment 的一部分已经完成」的共同理解,
  从而创造了透明度;
- 如果一个 Product Backlog 条目不满足 Definition of Done,它就**不能被发布,甚至不能在
  Sprint Review 上展示**,而是返回 Product Backlog 以待日后考虑。

如果 Increment 的 Definition of Done 是组织标准的一部分,那么所有 Scrum 团队都必须将其作为
**最低要求**来遵循。如果它不是组织标准,Scrum 团队必须为产品创建适合的 Definition of Done。

Developers 必须遵循 Definition of Done。如果有多个 Scrum 团队共同开发同一个产品,他们必须
**共同定义并遵守同一个** Definition of Done。

## 8. 结语

Scrum 是免费的,并在本指南中提供。Scrum 框架,正如本文所描述的,是**不可变的**。虽然只实施
Scrum 的部分内容是可能的,但**其结果不是 Scrum**。Scrum 只以其整体形式存在,并且作为其他
技术、方法和实践的容器时能很好地发挥作用。

### 致谢

成千上万的人为 Scrum 做出了贡献。在这些人当中,我们应特别感谢在最初十年中发挥了关键作用的人:
首先是 Jeff Sutherland 与 Jeff McKenna、John Scumniotales 的合作,以及 Ken Schwaber 与
Mike Smith、Chris Martin 的合作,还有他们所有人共同的工作。此后许多人做出了贡献,没有他们的
帮助,Scrum 不会被改进成今天的样子。

### Scrum 指南历史

Ken Schwaber 和 Jeff Sutherland 于 1995 年在 OOPSLA 会议上首次共同发表了 Scrum。那次发表
实质上记录了两人在之前几年中积累的经验,并使 Scrum 首次获得了公开定义。

Scrum 指南记录了 Scrum 自那以后 30 多年的发展历程。其他资料提供了模式、过程和见解,作为
对 Scrum 框架的补充。这些可以提升生产力、价值、创造力和满意度。

---

## 附录 A:速查表

> 以下附录为补充说明,不属于 Scrum 指南正文。

### A.1 框架全景

```text
            Product Goal(承诺)
                  │
        ┌─────────▼──────────┐
        │   Product Backlog  │◄──────── Backlog Refinement(持续进行)
        └─────────┬──────────┘                 ▲
                  │ Sprint Planning           │ 反馈
                  ▼ (Why / What / How)        │
        ┌────────────────────┐                │
        │   Sprint Backlog   │  Sprint Goal(承诺)
        └─────────┬──────────┘                │
                  │ Sprint(≤ 1 个月)          │
                  │  ├─ Daily Scrum(每天 15 分钟)
                  ▼                           │
        ┌────────────────────┐                │
        │     Increment      │  Definition of Done(承诺)
        └─────────┬──────────┘                │
                  ▼                           │
           Sprint Review ─────────────────────┘
                  ▼
        Sprint Retrospective ──► 改进进入下一个 Sprint
```

### A.2 3-5-3 结构

| 类别 | 内容 |
|---|---|
| 3 个职责 | Product Owner、Scrum Master、Developers |
| 5 个事件 | Sprint(容器)、Sprint Planning、Daily Scrum、Sprint Review、Sprint Retrospective |
| 3 个工件 | Product Backlog、Sprint Backlog、Increment |
| 3 个承诺 | Product Goal、Sprint Goal、Definition of Done |
| 3 个支柱 | 透明、检视、适应 |
| 5 个价值观 | 承诺、专注、开放、尊重、勇气 |

### A.3 时间盒(以一个月的 Sprint 为基准)

| 事件 | 最长时长 | 参与者 | 产出 |
|---|---|---|---|
| Sprint | ≤ 1 个月 | 整个 Scrum 团队 | 一个或多个满足 DoD 的 Increment |
| Sprint Planning | 8 小时 | 整个 Scrum 团队(可邀请他人) | Sprint Goal + Sprint Backlog |
| Daily Scrum | 15 分钟 | Developers | 下一天的可执行计划 |
| Sprint Review | 4 小时 | Scrum 团队 + 关键利益相关者 | 调整后的 Product Backlog |
| Sprint Retrospective | 3 小时 | Scrum 团队 | 改进措施(可放入下个 Sprint Backlog) |

Sprint 越短,Sprint Planning、Review、Retrospective 通常越短。Backlog Refinement 是持续
活动,**不是**正式事件,没有规定时间盒。

### A.4 职责一览

| 职责 | 对什么负责 | 典型工作 |
|---|---|---|
| Product Owner | 最大化产品价值 | Product Goal、Backlog 条目创建与排序、确保 Backlog 透明 |
| Scrum Master | Scrum 的建立与团队效能 | 指导自我管理、移除障碍、确保事件发生并守住时间盒 |
| Developers | 每个 Sprint 创造可用的 Increment | Sprint Backlog、遵守 DoD、每天朝 Sprint Goal 调整计划 |

## 附录 B:相对 2017 版的主要变化

| 方面 | 2017 版 | 2020 版 |
|---|---|---|
| 规定性 | 包含较多具体做法(如 Daily Scrum 三个问题) | 删减或弱化规定性语言,更精简(约 13 页) |
| 团队概念 | Scrum 团队内含「开发团队(Development Team)」 | 只有一个 Scrum 团队,包含 Developers 这一职责,消除「团队中的团队」 |
| 职责措辞 | 角色(roles) | 职责(accountabilities) |
| 自组织 / 自我管理 | 自组织(self-organizing) | 自我管理(self-managing):决定谁、做什么、怎么做 |
| Product Goal | 无 | 新增,作为 Product Backlog 的承诺 |
| 承诺 | 仅 DoD 与 Sprint Goal 被提及 | 每个工件都有一个承诺 |
| Sprint Planning | 两个议题(What、How) | 三个议题,新增 **Why** |
| Daily Scrum 三问题 | 推荐的结构 | 删除;只要求聚焦 Sprint Goal 并产出次日计划 |
| Scrum Master | 服务型领导(servant-leader) | 「服务于 Scrum 团队和更大组织的真正领导者」 |
| 适用范围 | 以 IT / 软件语境为主 | 语言更通用,减少 IT 术语 |

## 附录 C:常见误解

| 误解 | 指南的实际说法 |
|---|---|
| Daily Scrum 就是回答「昨天做了什么、今天做什么、有什么障碍」 | 2020 版已删除三问题;结构自定,但必须聚焦 Sprint Goal 进展并产出次日计划 |
| Sprint Review 是演示会 / 验收关卡 | 是工作会议;不是释放价值的关卡,Increment 可在 Sprint 中随时交付 |
| Sprint 期间范围完全冻结 | 不得危及 Sprint Goal,但范围可以随学习与 PO 澄清和重新协商 |
| Product Owner 可以由委员会担任 | PO 是一个人;可以代表众多利益相关者,但不是委员会 |
| 燃尽图 / 速率是 Scrum 必需的 | 这些预测实践有用,但不属于 Scrum 必需部分,也不能取代经验主义 |
| 「Definition of Ready」是 Scrum 的一部分 | 指南只说「能在一个 Sprint 内完成的条目被认为已准备好被选择」;DoR 是常见的补充实践 |
| 故事点、用户故事是 Scrum 的一部分 | 指南只要求 Developers 负责估算规模,不规定估算单位或条目格式 |
| 只采用 Scrum 的一部分也算 Scrum | 可以只用一部分,但「其结果不是 Scrum」 |
| Scrum Master 是项目经理 | Scrum Master 对 Scrum 的建立和团队效能负责,不分派任务;团队自我管理 |
| 回顾的改进项可以以后再说 | 最具影响力的改进应尽快处理,甚至可以加入下一个 Sprint Backlog |

## 附录 D:术语对照

| 英文 | 本文译法 | 备注 |
|---|---|---|
| Accountability | 职责 | 2020 版替代 role |
| Artifact | 工件 | |
| Commitment | 承诺 | 每个工件一个 |
| Cross-functional | 跨职能 | |
| Daily Scrum | 每日站会 / Daily Scrum | 指南并不要求站着开 |
| Definition of Done (DoD) | 完成的定义 | |
| Developers | 开发者 | 泛指所有为创造价值做贡献的人 |
| Empiricism | 经验主义 | |
| Event | 事件 | |
| Increment | 增量 | |
| Lean thinking | 精益思维 | |
| Product Backlog (PB) | 产品待办列表 | |
| Product Backlog Item (PBI) | 产品待办条目 | |
| Product Goal | 产品目标 | |
| Product Owner (PO) | 产品负责人 | |
| Refinement | 细化 | 持续活动,非正式事件 |
| Self-managing | 自我管理 | |
| Sprint | 冲刺 | |
| Sprint Backlog (SB) | 冲刺待办列表 | |
| Sprint Goal | 冲刺目标 | |
| Sprint Planning / Review / Retrospective | 冲刺计划 / 评审 / 回顾 | |
| Stakeholder | 利益相关者 | |
| Timebox | 时间盒 | |
| Transparency / Inspection / Adaptation | 透明 / 检视 / 适应 | 三大支柱 |

## 附录 E:与 herdr-scrum 的对应关系

本仓库在「个人 + Agent」场景下实践 Scrum:人承担 Product Owner 与 Scrum Master,编码 Agent
承担 Developers 的大部分执行工作。各要素在本项目中的当前实现与缺口,以及补齐计划,见
[路线图](roadmap.md)。

简要对应(截至 0.2.0):

| Scrum 要素 | herdr-scrum |
|---|---|
| Product Backlog | Backlog 列、`item rank`、优先级、标签、父子层级、依赖 |
| Sprint | `sprint start / schedule / edit / close`,未完成项关闭时回 Backlog |
| Sprint Planning | TUI 规划器(`G`)、`plan --from plan.json`、需求文档 |
| Sprint Backlog | 冲刺内工作项、容量、WIP 限制 |
| Daily Scrum | `standup` 报告 |
| Increment / DoD | 部分:Agent 审核 + finalize 合并门禁;尚无显式 DoD(路线图 M8) |
| Sprint Review | 尚无(路线图 M9) |
| Sprint Retrospective | `retro write` 模板;行动项闭环见路线图 M9 |
| Product Goal | 尚无(路线图 M10) |
| 预测实践 | 燃尽图 + 理想线、CFD、速率、前置/周期时间 |
