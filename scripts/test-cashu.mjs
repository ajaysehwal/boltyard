// See CONTRIBUTING.md. Only ephemeral regtest networks; no public tunnels.
import assert from "node:assert/strict";
import { promisify } from "node:util";
import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { Wallet } from "@cashu/cashu-ts";

const home = mkdtempSync(join(tmpdir(), "boltyard-cashu-"));
const network = "cashu-" + randomUUID().slice(0, 12);
const exec = promisify(execFile);
async function run(command, ...args) {
  const { stdout } = await exec(
    process.argv[2] ?? "boltyard",
    [command, network, ...args],
    {
      env: { ...process.env, BOLTYARD_HOME: home },
      encoding: "utf8",
    },
  );
  return stdout.trim();
}

async function topUp(node) {
  const url = await run("cashu", node, "on");
  assert.match(url, /^http:\/\/127\.0\.0\.1:\d+$/);
  const wallet = new Wallet(url);
  await wallet.loadMint();
  const quote = await wallet.createMintQuoteBolt11(1024);
  await run("pay", "bob", quote.request);
  for (let i = 0; i < 60; i++) {
    if ((await wallet.checkMintQuoteBolt11(quote.quote)).state === "PAID") {
      const proofs = await wallet.mintProofsBolt11(1024, quote.quote);
      console.log(node, "minted 1024 sat");
      return { node, proofs };
    }
    await sleep(500);
  }
  assert.fail("mint did not see the payment");
}

async function spend({ node, proofs }) {
  const wallet = new Wallet(await run("cashu", node));
  await wallet.loadMint();
  const invoice = await run("invoice", "bob", "500");
  const quote = await wallet.createMeltQuoteBolt11(invoice);
  const { send } = await wallet.send(
    quote.amount.add(quote.fee_reserve),
    proofs,
    { includeFees: true },
  );
  const result = await wallet.meltProofsBolt11(quote, send);
  assert.equal(result.quote.state, "PAID");
  console.log(node, "paid 500 sat");
}

try {
  await run("new", "--template", "mixed");
  const wallets = [await topUp("alice"), await topUp("carol")];
  await run("snapshot", "funded");
  await run("down");
  await run("up");
  for (const wallet of wallets) await spend(wallet);
  await run("restore", "funded", "--yes");
  for (const wallet of wallets) await spend(wallet);
} finally {
  await run("rm", "--yes");
  rmSync(home, { recursive: true, force: true });
}
