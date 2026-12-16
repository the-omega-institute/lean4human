# 配置 GitHub Actions 的部署 Key

[English](credentials.md) · **简体中文**

用自己已登录的 NyxID 账号创建一把限期 Agent Key。它只能读取指定应用和部署状态，并提交该应用的镜像更新。NyxID 会核对项目名、应用名、查询参数和 PUT 请求体。Web 和 API 的镜像字段允许字符串。关联私有统计 Worker 后，仅额外允许修改其镜像，其他字段保持固定，NyxID 当前的字符串规则只支持长度上限；Actions 根据本仓包名及本次构建产生的摘要构造镜像地址。持有这把 Key 的人可以替换受管服务的代码，应按生产部署凭据保管。[NyxID 操作范围](https://github.com/ChronoAIProject/NyxID/blob/34d0fed24694e82b33c22e73a63527e1b6b59d06/docs/AGENT_OPERATION_SCOPES.md)

## 确定目标

准备好 `nyxid`（支持 `api-key operations --inputs`）、GitHub CLI、jq、Node 和 Bash。在派生仓库根目录设置下列环境变量。把示例值换成自己的仓库、项目、应用，组织应用还要填组织 UUID。以下命令将把 Secret 保存在此仓库的 `production` Environment。

```bash
export GITHUB_REPOSITORY=your-org/your-repo
export CD_PROJECT=apps CD_APP=my-app
export CD_ORG=''  # 组织应用填 UUID
```

应用已存在时，以下步骤会读取当前配置。应用尚未创建时，先从一次手动发布下载本次构建的创建规格，将 `CREATE_SPEC` 设为该 `app.json` 的本机路径。首次创建后，平台会在已存储的规格中补齐默认值，用线上配置刷新一次权限。两种情况下，后续自行调整环境变量、资源或服务清单后，都用当前规格刷新权限。[发布工件及首次部署](README.zh.md)

## 创建、收窄并保存

在已登录 NyxID 和 GitHub 的同一终端用 Bash 运行。Key 原文仅在此脚本的进程和传给 GitHub 的标准输入中使用。保留命令打印的 Key ID，以便刷新权限及轮换。

```bash
(
  set +x
  set -euo pipefail
  umask 077
  temp=$(mktemp -d)
  trap 'rm -f -- "$temp/app" "$temp/operations" "$temp/inputs" "$temp/saved"; rmdir -- "$temp"' EXIT

  cd_path="api/v1/projects/$CD_PROJECT/apps/$CD_APP"
  org_args=()
  if [[ -n "$CD_ORG" ]]; then
    org_args=(--org "$CD_ORG")
    cd_path+="?org_id=$CD_ORG"
  fi
  if [[ -n "${CREATE_SPEC:-}" ]]; then
    cp "$CREATE_SPEC" "$temp/app"
  else
    nyxid proxy request chrono-cd "$cd_path" --output json > "$temp/app"
  fi
  # 刷新权限时传入 KEY_ID，复用已保存在 GitHub 的 Key。
  if [[ -z "${KEY_ID:-}" ]]; then
    created=$(nyxid api-key create --terminal --name "$CD_APP-actions" \
      --scopes proxy --allowed-services chrono-cd --expires-in-days 90 "${org_args[@]}" --output json)
    KEY_ID=$(jq -er '.id' <<< "$created")
    echo "部署 Key ID $KEY_ID"
    jq -e '.full_key | type == "string" and length > 0' <<< "$created" >/dev/null
  fi

  nyxid api-key operations "$KEY_ID" --output json > "$temp/operations"
  cargo +1.97.0 run --quiet --locked --manifest-path infra/chrono-cd/Cargo.toml -- scope "$temp/app" "$temp/operations" > "$temp/inputs"
  selected=()
  while IFS= read -r endpoint; do selected+=(--allow-endpoint "$endpoint"); done < <(jq -r 'keys[]' "$temp/inputs")
  nyxid api-key operations "$KEY_ID" --service chrono-cd "${selected[@]}" \
    --inputs "$temp/inputs" --output json > /dev/null
  nyxid api-key operations "$KEY_ID" --output json > "$temp/saved"
  jq -e --slurpfile expected "$temp/inputs" '
    length == 1 and (.[0] | .service_slug == "chrono-cd" and .all_operations == false
      and (.endpoint_ids | sort) == ($expected[0] | keys) and .inputs == $expected[0]
      and ((.rules // []) | length) == 0)' "$temp/saved" > /dev/null

  if [[ -n "${created:-}" ]]; then
    jq -ej '.full_key | select(type == "string" and length > 0)' <<< "$created" |
      gh secret set CHRONO_CD_API_KEY --env production --repo "$GITHUB_REPOSITORY"
  fi
)
```

若创建 Key 后权限写入失败，终端会保留 NyxID 的错误和 Key ID；使用 `nyxid api-key delete "$KEY_ID" --yes` 撤销未使用的 Key，再处理报错。使用新建规格做过首次部署后，执行 `unset CREATE_SPEC`，将刚记录的编号赋给 `KEY_ID`，再运行上面的脚本即可按线上规格刷新权限。轮换部署凭据时用新 Key 替换 Secret，在线上验收通过后撤销旧 Key。

## 无人值守的确认策略

用 `nyxid approval service-configs --output json` 查看个人策略，组织应用加 `--org "$CD_ORG"`。已有策略允许该 Key 的两个 GET 和该应用的 PUT 时，可直接部署。若 PUT 会触发人工确认，由该应用所有者在当前 chrono-cd 服务策略中加入一条精确的 `auto_allow` 规则，方法为 `PUT`，资源路径为 `/api/v1/projects/<项目>/apps/<应用>`。如果读取应用及其 `/status` 也需要确认，分别为上述两个精确 GET 添加规则。规则按顺序匹配；保留已有规则和默认行为，并核对所在组织对强制审批的要求。`nyxid approval set-config --rule` 会替换整组规则，已有共享策略的管理者需连同现有条目一起保存。[NyxID 审批规则与 CLI 参数](https://github.com/ChronoAIProject/NyxID/blob/34d0fed24694e82b33c22e73a63527e1b6b59d06/cli/src/commands/approval.rs)
