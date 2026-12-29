import { useQuery } from "@tanstack/react-query";
import { Globe } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { NodeState } from "../bindings/NodeState";
import { useAction } from "../store";
import { Button, CashuLogo, CopyRow, Section } from "../ui";

/** A mint has its own address and never shares the node's admin tunnel. */
export function Cashu({ network, node }: { network: string; node: NodeState }) {
  const { name } = node;
  const running = node.status === "running";
  const { data: mint, error } = useQuery({
    queryKey: ["cashu", network, name, node.status, node.cashu, node.cashu_running],
    queryFn: () => api.cashu(network, name),
    enabled: running && node.cashu,
    refetchInterval: 5000,
  });
  const toggle = useAction(api.setCashu);
  const tunnel = useAction(api.setCashuTunnel);
  const [confirm, setConfirm] = useState(false);
  const local = running && node.cashu && mint?.url;
  const remote = local && mint.public_url;
  const url = remote || local;
  const failed = error ? String(error) : mint?.error;
  const problem = node.cashu && failed ? `${name}: ${failed}` : undefined;
  if (!running) {
    return (
      <Section title="Cashu mint" icon={<CashuLogo />}>
        <p className="text-muted">
          The mint will start with {name}. Turning it off keeps its data.
        </p>
        <Button busy={toggle.pending} onClick={() => toggle.run([network, name, false])}>
          Turn off mint
        </Button>
      </Section>
    );
  }
  return (
    <Section
      title="Cashu mint"
      icon={<CashuLogo />}
      action={
        url ? (
          <span className={remote ? "text-warn" : "text-ok"}>{remote ? "Public" : "Local"}</span>
        ) : undefined
      }
    >
      {url ? (
        <>
          <p className="text-muted">
            Use this address in a Cashu wallet to mint and redeem regtest ecash through {name}.
          </p>
          <CopyRow label="Mint URL" value={url} />
          {remote ? (
            <>
              <p className="text-warn">
                Anyone with the address can use this test mint. Cloudflare can read its traffic.
              </p>
              <Button busy={tunnel.pending} onClick={() => tunnel.run([network, name, false])}>
                Close mint tunnel
              </Button>
            </>
          ) : confirm ? (
            <>
              <p className="text-warn">
                Open a temporary public address? Anyone with the link can use this test mint.
                Cloudflare can read its traffic. Stopping the node closes the tunnel.
              </p>
              <div className="flex gap-2">
                <Button disabled={tunnel.pending} onClick={() => setConfirm(false)}>
                  Cancel
                </Button>
                <Button
                  icon={Globe}
                  busy={tunnel.pending}
                  onClick={() => tunnel.run([network, name, true], () => setConfirm(false))}
                >
                  Open mint tunnel
                </Button>
              </div>
            </>
          ) : (
            <Button icon={Globe} disabled={toggle.pending} onClick={() => setConfirm(true)}>
              Use from a phone
            </Button>
          )}
        </>
      ) : (
        <p className={problem ? "break-words text-warn select-text" : "text-muted"}>
          {!node.cashu
            ? `Runs a local CDK mint backed by ${name}. Its ecash is saved with the node.`
            : (problem ?? "Checking the mint…")}
        </p>
      )}
      {!url && (
        <Button busy={toggle.pending} onClick={() => toggle.run([network, name, true])}>
          {!toggle.pending && <CashuLogo />}
          {node.cashu ? "Retry mint" : "Enable Cashu mint"}
        </Button>
      )}
      {node.cashu && (
        <Button
          busy={toggle.pending}
          disabled={tunnel.pending}
          onClick={() => toggle.run([network, name, false], () => setConfirm(false))}
        >
          Turn off mint
        </Button>
      )}
    </Section>
  );
}
