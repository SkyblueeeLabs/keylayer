#!/bin/bash
# setup-signing.sh — 一次性创建专用签名钥匙串
#
# 为什么不用 login 钥匙串：那里面的私钥受 ACL 保护，codesign 读取时会弹
# 「想使用钥匙串中的密钥」对话框，无人值守时直接卡死；用固定密码的独立
# 钥匙串，构建脚本可以自己 unlock，签名稳定且不打断流程。
#
# 签名身份稳定之后，TCC（输入监控 / 设备控制与数据访问）的授权记录绑定在
# 证书上，重新编译不会再失效——不需要每次重建都 tccutil reset + 重新授权。
#
# 用法：bash scripts/setup-signing.sh
set -euo pipefail
cd "$(dirname "$0")/.."

CERT="KeyLayer Local Dev"
KC="$HOME/Library/Keychains/keylayer-signing.keychain-db"
KC_PASS="keylayer-local"

if [ -f "$KC" ] && security find-identity -p codesigning "$KC" 2>/dev/null | grep -q "$CERT"; then
    echo "签名身份已就绪：$KC"
    security find-identity -p codesigning "$KC" | head -3
    exit 0
fi

echo "[1/4] 创建钥匙串 $KC"
security create-keychain -p "$KC_PASS" "$KC" 2>/dev/null || true
# 不自动锁定，避免长时间构建后签名时才要求解锁
security set-keychain-settings -lut 21600 "$KC"
security unlock-keychain -p "$KC_PASS" "$KC"

echo "[2/4] 生成自签名代码签名证书"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
cat > "$TMP/openssl.cnf" <<'CNF'
[req]
distinguished_name = dn
x509_extensions = v3
prompt = no
[dn]
CN = KeyLayer Local Dev
[v3]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CNF
openssl req -x509 -newkey rsa:2048 -sha256 -nodes -days 3650 \
    -config "$TMP/openssl.cnf" -keyout "$TMP/key.pem" -out "$TMP/cert.pem" >/dev/null 2>&1
# OpenSSL 3 默认的加密格式 macOS 钥匙串不认，优先 legacy，失败退回 3DES
if ! openssl pkcs12 -export -legacy -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
    -out "$TMP/cert.p12" -passout pass:keylayer-local >/dev/null 2>&1; then
    openssl pkcs12 -export -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 \
        -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
        -out "$TMP/cert.p12" -passout pass:keylayer-local
fi

echo "[3/4] 导入并放开私钥访问"
security import "$TMP/cert.p12" -k "$KC" -P keylayer-local -T /usr/bin/codesign -A >/dev/null
# 关键一步：不做 partition list，codesign 每次都会弹窗等授权
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$KC_PASS" "$KC" >/dev/null 2>&1
# 让系统在签名时能找到这把钥匙（不设为默认，避免影响其它签名）
security list-keychains -d user | grep -q "keylayer-signing" || \
    security list-keychains -d user -s $(security list-keychains -d user | tr -d '"') "$KC"

echo "[4/4] 验证"
security find-identity -p codesigning "$KC" | head -3
echo ""
echo "完成。之后 bash scripts/build.sh 会自动用这把证书签名，"
echo "重建不再丢失输入监控 / 设备控制与数据访问的授权。"
