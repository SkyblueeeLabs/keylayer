#!/bin/bash
# reauthorize.sh — 重建后重新授权（仅在 ad-hoc 签名时需要）
#
# 用 setup-signing.sh 建立稳定证书后，重建不会让授权失效，不需要跑这个。
# 只有在证书不可用、回退 ad-hoc 的情况下，每次重建都要清一次 TCC 记录。
#
# 用法：bash scripts/reauthorize.sh
set -uo pipefail
cd "$(dirname "$0")/.."

BUNDLE="com.skyblueee.keylayer"

echo "[1/3] 退出正在运行的 KeyLayer"
pkill -x KeyLayer 2>/dev/null || true
sleep 1

echo "[2/3] 清除失效的授权记录"
tccutil reset Accessibility "$BUNDLE" 2>&1 || echo "  (设备控制与数据访问：无记录)"
tccutil reset ListenEvent "$BUNDLE" 2>&1 || echo "  (输入监控：无记录)"

echo "[3/3] 重新启动 App"
open KeyLayer.app

echo ""
echo "接着在面板里点「请求系统授权」，勾选 KeyLayer 即可。"
echo "面板状态会显示还缺哪一项：输入监控 / 设备控制与数据访问。"
