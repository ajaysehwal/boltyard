# Gives an Eclair node a wallet of its own in Bitcoin Core, and starts it.
#
# Eclair keeps its coins in Bitcoin Core, and has no wallet and no password of its own. Both are made
# up once and kept with the node's data, so that they follow it into snapshots, exports and copies.
set -eu
umask 077
own=/data/boltyard
mkdir -p "$own"

# Prints what a file holds, or makes something up. The file can come from an import, so anything
# that is more than letters and digits is replaced.
kept() {
    value=$(cat "$own/$1" 2>/dev/null || true)
    case "$value" in
    '' | *[!a-z0-9]*)
        value=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
        printf %s "$value" >"$own/$1.new"
        mv "$own/$1.new" "$own/$1"
        ;;
    esac
    printf %s "$value"
}
password=$(kept password)
wallet=eclair$(kept wallet)

rpc() {
    curl --silent --max-time 60 --user "$RPC_LOGIN" "http://$RPC_HOST/" \
        --data "{\"method\":\"$1\",\"params\":$2}" || true
}
tries=0
until rpc listwallets '[]' | grep -q "\"$wallet\""; do
    loaded=$(rpc loadwallet "[\"$wallet\",true]")
    case "$loaded" in
    # There is none with this name yet.
    *'"code":-18'*) loaded=$(rpc createwallet "{\"wallet_name\":\"$wallet\",\"load_on_startup\":true}") ;;
    esac
    tries=$((tries + 1))
    if [ "$tries" -gt 60 ]; then
        echo "Bitcoin Core does not open the wallet of this node: $loaded"
        exit 1
    fi
    sleep 0.5
done

# Eclair's own settings also write the log to the data, where it can take gigabytes, and log every
# message between nodes twice.
cat >"$own/logback.xml" <<'XML'
<configuration>
    <appender name="CONSOLE" class="ch.qos.logback.core.ConsoleAppender">
        <encoder>
            <pattern>%d %-5level %replace(%logger{24}){'\$.*',''}%X{category}%X{nodeId}%X{channelId}%X{paymentHash}%.-11X{parentPaymentId}%.-11X{paymentId}%.-11X{txPublishId} - %msg%ex{12}%n</pattern>
        </encoder>
    </appender>
    <logger name="fr.acinq.eclair.Diagnostics" level="OFF"/>
    <root level="INFO">
        <appender-ref ref="CONSOLE"/>
    </root>
</configuration>
XML

# Boltyard's image has it in the first folder, and the one of ACINQ in the second.
for folder in /opt/eclair /app/eclair-node; do
    program=$folder/bin/eclair-node.sh
    [ -f "$program" ] || continue
    # Later options win. The address is not the name, because some versions of LND disconnect from
    # nodes that announce one.
    exec bash "$program" \
        "-Dlogback.configurationFile=$own/logback.xml" \
        "-Declair.server.public-ips.0=$(hostname -i | cut -d ' ' -f 1)" \
        "$@" \
        "-Declair.bitcoind.wallet=$wallet" \
        "-Declair.api.password=$password"
done
echo "this image has no Eclair"
exit 1
