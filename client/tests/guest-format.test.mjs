import { execFileSync } from "node:child_process";
import test from "node:test";

test("the guest page's copy of format.ts is the newest (else: bash scripts/build_guest_format.sh)", () => {
  execFileSync("bash", ["../scripts/build_guest_format.sh", "--check"], { stdio: "pipe" });
});
