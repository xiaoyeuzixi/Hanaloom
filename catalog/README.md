# Hanaloom 模型目录

`model-presets.json` 保存模型标识、已知别名、上下文长度和资料来源。在「设置 → 模型服务」获取模型时，应用用这些信息匹配服务商返回的型号。发送请求时仍使用服务商提供的完整模型 ID。

目录只收录有 2026 年发布日期的对话模型。匹配结果用作配置参考，实际可用的能力和限额取决于接入的服务。目录不保存服务地址、账号或密钥。

维护者可以使用 [导入脚本](../scripts/import-model-catalog.py) 读取固定提交的 [Models.dev](https://github.com/anomalyco/models.dev) 源码归档。更新后，请一并核对来源、发布日期和[许可声明](../app/public/licenses/model-catalog/models-dev-MIT.txt)，再运行 `npm run test:models`。
