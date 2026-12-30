import test from "node:test"; import assert from "node:assert/strict"; import { pathToFileURL } from "node:url";
const { chatKey, chatOf } = await import(pathToFileURL(process.env.PHONENOTES_JS));
test("a chat in a notification is named, and what is not one is nothing", () => {
  for (const c of [{ server_id: "farder://abc?x=1|2", channel_id: 7 }, { server_id: "1.2.3.4:4433", channel_id: 0 }]) assert.deepEqual(chatOf(chatKey(c)), c);
  for (const bad of ["", "|", "|3", "a|", "a|-1", "a|1.5", "a|x", "a", "a|99999999999999999999"]) assert.equal(chatOf(bad), null, bad);
});
