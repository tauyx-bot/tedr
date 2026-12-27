import assert from "node:assert/strict";
import test from "node:test";
import { mkdtemp, readdir, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { keepImagesIn, readInlineImage, rememberSentImage, splitImagePaths, withImagePaths } from "../src/history/inline-images.ts";
import { CursorCli, cursorCliReader } from "../src/providers/cursor-cli.ts";
import { CodexAdapter, CursorAdapter, PiAdapter, type AgentEvent, type LineTransport } from "../src/providers/index.ts";

test("Cursor CLI events: partial text once, tools shown, refused tools explained once", () => {
  const read = cursorCliReader();
  const say = (text: string, extra: object) => read({ type: "assistant", message: { content: [{ type: "text", text }] }, ...extra });
  const tool = (subtype: string, call: object, id = "t1") => read({ type: "tool_call", subtype, call_id: id, tool_call: { ...call, toolCallId: id } });
  assert.deepEqual([...say("开", { timestamp_ms: 1 }), ...say("始", { timestamp_ms: 2 })].map((event) => event.delta), ["开", "始"]);
  assert.deepEqual(say("开始", { timestamp_ms: 3, model_call_id: "m" }), []);
  assert.deepEqual(tool("started", { shellToolCall: { args: { command: "echo one", parsingResult: {} } } }), [
    { type: "tool-started", callId: "t1", name: "shell", args: "echo one" },
  ]);
  const refused = { shellToolCall: { args: { command: "echo one" }, result: { rejected: { command: "echo one", reason: "" } } } };
  const first = tool("completed", refused);
  assert.deepEqual(first.map((event) => event.type), ["tool-ended", "notice"]);
  assert.equal(first[0]!.isError, true);
  assert.deepEqual(tool("completed", refused, "t2").map((event) => event.type), ["tool-ended"]);
  const [done] = tool("completed", { readToolCall: { args: { path: "a.txt" }, result: { success: { content: "hello\n" } } } }, "t3");
  assert.deepEqual([done!.name, done!.result, done!.isError], ["read", "hello\n", false]);
  // Without partial events the whole message is all there is.
  assert.deepEqual(say("完成", {}).map((event) => event.delta), ["完成"]);
  assert.deepEqual(read({ type: "result", result: "开始完成" }), []);
});

test("Cursor CLI never resends unconfirmed input after a disconnect", async () => {
  const run = async (plays: Array<{ lines?: object[]; stderr?: string }>) => {
    const sent: string[] = [];
    const events: AgentEvent[] = [];
    let closed = 0;
    const cli = new CursorCli(null as any, "/work", "b61219f8-3dcf-4886-8a43-89a4744ae287", async (options) => {
      assert.match(options.commandLine, /--resume b61219f8-3dcf-4886-8a43-89a4744ae287 --model auto$/);
      const play = plays[sent.length]!;
      let line = (_: string) => {};
      let exit = () => {};
      return {
        stderrTail: play.stderr ?? "",
        onLine: (listener) => ((line = listener), () => {}),
        onExit: (listener) => ((exit = listener), () => {}),
        finishInput: (text) => {
          sent.push(text);
          queueMicrotask(() => { for (const event of play.lines ?? []) line(JSON.stringify(event)); exit(); });
        },
        close: async () => void closed++,
      };
    });
    const ended = new Promise<void>((done) => cli.onEvent((event) => {
      events.push(event);
      if (event.type === "error" || event.type === "turn-completed") done();
    }));
    await cli.setModel("auto");
    await cli.send("你好");
    await ended;
    await new Promise((done) => setTimeout(done, 150));
    assert.equal(closed, sent.length, "every process gives its pipes back");
    return { sent, types: events.map((event) => event.type), last: events.at(-1)! };
  };
  const lost = { stderr: "Error: [aborted] socket hang up" };
  const answer = [{ type: "assistant", message: { content: [{ type: "text", text: "好" }] } }, { type: "result", result: "好" }];

  const recovered = await run([{ lines: answer }]);
  assert.deepEqual(recovered.sent, ["你好\n"]);
  assert.deepEqual(recovered.types, ["turn-started", "text-delta", "turn-completed"]);

  const down = await run([lost, lost, lost]);
  assert.equal(down.sent.length, 1);
  assert.match(String(down.last.message), /未确认.*socket hang up/);

  // Cursor has the message once it has said anything, and other errors don't go away by themselves.
  assert.equal((await run([{ ...lost, lines: [{ type: "system", subtype: "init" }] }])).sent.length, 1);
  assert.equal((await run([{ stderr: "Workspace Trust Required" }])).sent.length, 1);
});

test("Cursor CLI gets pictures as files, and the history shows them as pictures again", async () => {
  const dir = await mkdtemp(join(tmpdir(), "cih-images-"));
  try {
    const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    keepImagesIn(dir);
    const sent: string[] = [];
    const cli = new CursorCli(null as any, "/work", "b61219f8-3dcf-4886-8a43-89a4744ae287", async () => ({
      stderrTail: "", onLine: () => () => {}, onExit: () => () => {}, finishInput: (text) => void sent.push(text), close: async () => {},
    }));
    await cli.send("看图", [{ kind: "image", data: png, mimeType: "image/png" }]);
    const [file] = await readdir(dir);
    assert.ok(sent[0]!.startsWith("看图\n\n") && sent[0]!.includes(`<image path="${join(dir, file!)}" />`));
    assert.equal((await readFile(join(dir, file!))).toString("base64"), png);
    const shown = splitImagePaths(sent[0]!.trim());
    assert.deepEqual(shown, { text: "看图", images: 1, imageRefs: [file!.slice(0, 64)] });
    assert.equal(rememberSentImage(png), shown.imageRefs![0], "the live message carries the same reference");
    await cli.close();
    // A path in a chat is never opened: only a hash counts, and only in our own directory.
    assert.deepEqual(splitImagePaths(withImagePaths("x", ["\\\\evil\\share\\a.png"])).imageRefs, [null]);
    assert.equal(readInlineImage("../" + file), null);
    assert.deepEqual(splitImagePaths("just text"), { text: "just text" });

    const other = new CursorCli(null as any, "/work", "b61219f8-3dcf-4886-8a43-89a4744ae287", async () => assert.fail("nothing may start"));
    await assert.rejects(other.send("看图", [{ kind: "image", data: Buffer.from("not a picture").toString("base64") }]), /图片发不出去/);
  } finally {
    keepImagesIn("");
    await rm(dir, { recursive: true, force: true });
  }
});

test("Cursor ACP: a session that couldn't start is asked for again", async () => {
  const start = async (failures: number, data: object) => {
    const tr = new FakeTransport();
    let asked = 0;
    tr.onSent = (m) => {
      if (m.method === "initialize") tr.reply(m.id, {});
      else if (m.method === "session/new") {
        if (asked++ < failures) queueMicrotask(() => tr.receive({ id: m.id, error: { code: -32603, message: "Internal error", data } }));
        else tr.reply(m.id, { sessionId: "s" });
      }
    };
    const adapter = await CursorAdapter.start({ transport: tr, cwd: "/work" });
    adapter.retryMs = 1;
    const result = await adapter.openSession().then((out) => out.sessionId, (error) => String(error.message));
    return [result, asked];
  };
  const offline = { message: "Failed to initialize session services" };
  assert.deepEqual(await start(2, offline), ["s", 3]);
  assert.match(String((await start(9, offline))[0]), /连不上 Cursor/);
  assert.deepEqual(await start(9, { message: "something else" }), ["Internal error", 1]);
});

class FakeTransport implements LineTransport {
  readonly sent: any[] = [];
  private readonly lineListeners = new Set<(line: string) => void>();
  private readonly closeListeners = new Set<(info: unknown) => void>();
  onSent: ((message: any) => void) | null = null;
  closed = false;

  writeLine(value: unknown): void {
    const message = typeof value === "string" ? JSON.parse(value) : value;
    this.sent.push(message);
    this.onSent?.(message);
  }
  onLine(listener: (line: string) => void): () => void {
    this.lineListeners.add(listener);
    return () => this.lineListeners.delete(listener);
  }
  onClose(listener: (info: unknown) => void): () => void {
    this.closeListeners.add(listener);
    return () => this.closeListeners.delete(listener);
  }
  receive(message: unknown): void {
    const line = JSON.stringify(message);
    for (const listener of this.lineListeners) listener(line);
  }
  async close(): Promise<void> {
    this.closed = true;
    for (const listener of this.closeListeners) listener({ reason: "test-close" });
  }
  reply(id: number | string, result: unknown): void {
    queueMicrotask(() => this.receive({ id, result }));
  }
}

function tick(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

test('Cursor: session-free model list, resume, config selection and explicit question answer',async()=>{
  const tr=new FakeTransport();
  let effort='medium';
  const option=(id:string,category:string,currentValue:string,values:string[])=>({id,name:id,type:'select',category,currentValue,options:values.map(value=>({name:value,value}))});
  const config=()=>[option('model','model','deep',['deep']),option('depth','thought_level',effort,['medium','high'])];
  tr.onSent=m=>{
    if(m.method==='initialize')tr.reply(m.id,{agentCapabilities:{sessionCapabilities:{resume:{}}}});
    if(m.method==='cursor/list_available_models')tr.reply(m.id,{models:[{value:'deep',name:'Deep',configOptions:config()}]});
    if(m.method==='session/resume')tr.reply(m.id,{configOptions:config()});
    if(m.method==='session/set_config_option'){effort=m.params.value;tr.reply(m.id,{configOptions:config()});}
  };
  const adapter=await CursorAdapter.start({transport:tr,cwd:'/tmp'});
  assert.deepEqual((await adapter.listModels())[0].reasoning,['medium','high']);
  assert(!tr.sent.some(m=>m.method==='session/new'));
  await adapter.openSession('history');assert.equal(adapter.settings().thinking,'medium');
  await adapter.setThinking('high');assert.equal(adapter.settings().thinking,'high');
  tr.receive({id:90,method:'cursor/ask_question',params:{questions:[{id:'branch',prompt:'分支',options:[{id:'1',label:'main'}]}]}});
  await tick();assert(!tr.sent.some(m=>m.id===90));
  await adapter.answer('90',{answers:{branch:['main']}});
  assert.deepEqual(tr.sent.at(-1).result.outcome.answers,[{questionId:'branch',selectedOptionIds:['1']}]);
  await adapter.close();
});

test("Codex adapter: initialize, list, resume, send, stream, interrupt", async () => {
  const tr = new FakeTransport();
  const events: AgentEvent[] = [];
  tr.onSent = (m) => {
    if (m.method === "initialize") tr.reply(m.id, { userAgent: "codex/0.180.0" });
    else if (m.method === "thread/list") tr.reply(m.id, { data: [{ id: "th1", name: "First", cwd: "/work", updatedAt: 1_700_000_000 }] });
    else if (m.method === "thread/resume") tr.reply(m.id, { thread: { id: "th1" } });
    else if (m.method === "thread/settings/update") {
      assert.deepEqual(m.params,{threadId:"th1",sandboxPolicy:{type:"dangerFullAccess"},approvalPolicy:"never"});
      tr.reply(m.id,{});
    }
    else if (m.method === "turn/start") tr.reply(m.id, { turn: { id: "turn1" } });
    else if (m.method === "turn/interrupt") tr.reply(m.id, {});
  };
  const adapter = await CodexAdapter.start({ transport: tr, cwd: "/work" });
  adapter.onEvent((event) => events.push(event));
  assert.equal(adapter.version, "codex/0.180.0");
  assert.deepEqual(tr.sent.find((m) => m.method === "initialize")?.params.clientInfo.name, "tedr");
  assert.equal(tr.sent.some((m) => m.method === "initialized"), true);

  const sessions = await adapter.listSessions();
  assert.equal(sessions.length, 1);
  assert.equal(sessions[0]!.id, "th1");
  assert.equal(sessions[0]!.updatedAt, 1_700_000_000_000);

  assert.deepEqual(await adapter.openSession("th1"), { sessionId: "th1" });
  const send = await adapter.send("你好");
  assert.equal(send.turnId, "turn1");
  assert.equal((tr.sent.find((m) => m.method === "turn/start")?.params.input as any[])[0].text, "你好");
  await adapter.interrupt();
  assert.deepEqual(tr.sent.find((m) => m.method === "turn/interrupt")?.params, { threadId: "th1", turnId: "turn1" });

  tr.receive({ method: "turn/started", params: { threadId: "th1", turn: { id: "turn1" } } });
  tr.receive({ method: "item/agentMessage/delta", params: { threadId: "th1", itemId: "i1", delta: "你" } });
  tr.receive({ method: "item/agentMessage/delta", params: { threadId: "th1", itemId: "i1", delta: "好" } });
  tr.receive({ method: "turn/completed", params: { threadId: "th1", turn: { id: "turn1", status: "completed" } } });
  await tick();
  assert.deepEqual(events.filter((e) => e.type === "text-delta").map((e) => e.delta).join(""), "你好");
  assert.equal(events.some((e) => e.type === "turn-completed"), true);

  await adapter.close();
  assert.equal(tr.closed, true);
});

test("Pi adapter: state, new session, prompt stream, tool events and abort", async () => {
  const tr = new FakeTransport();
  const events: AgentEvent[] = [];
  let sessionFile = "/tmp/s.json";
  tr.onSent = (m) => {
    if (m.type === "get_state")
      queueMicrotask(() => tr.receive({ id: m.id, type: "response", command: "get_state", success: true, data: { sessionFile } }));
    else if (m.type === "new_session") {
      sessionFile = "/tmp/n.json";
      queueMicrotask(() => tr.receive({ id: m.id, type: "response", command: "new_session", success: true, data: { sessionFile: "/tmp/n.json" } }));
    }
    else if (m.type === "abort")
      queueMicrotask(() => tr.receive({ id: m.id, type: "response", command: "abort", success: true, data: {} }));
  };
  const adapter = await PiAdapter.start({ transport: tr, cwd: "/work" });
  adapter.onEvent((event) => events.push(event));
  assert.deepEqual(await adapter.openSession(), { sessionId: "/tmp/n.json" });
  assert.deepEqual(tr.sent.map(m=>m.type), ['new_session','get_state']);

  assert.deepEqual(await adapter.send("hi"), { accepted: true });
  assert.deepEqual(tr.sent.find((m) => m.type === "prompt")?.message, "hi");
  tr.receive({ type: "agent_start" });
  tr.receive({ type: "message_update", assistantMessageEvent: { type: "text_delta", delta: "hello" } });
  tr.receive({ type: "tool_execution_start", toolCallId: "c1", toolName: "bash", args: { command: "pwd" } });
  tr.receive({ type: "tool_execution_end", toolCallId: "c1", toolName: "bash", isError: false, result: {} });
  // A run that will be retried isn't the end of the turn; "settled" is.
  tr.receive({ type: "agent_end", willRetry: true, messages: [{ role: "assistant", stopReason: "error", errorMessage: "529" }] });
  tr.receive({ type: "agent_start" });
  tr.receive({ type: "agent_end", willRetry: false, messages: [{ role: "assistant", stopReason: "stop" }] });
  assert.equal(events.some((e) => e.type === "turn-completed"), false);
  assert.equal(events.filter((e) => e.type === "retrying").length, 1);
  tr.receive({ type: "agent_settled", aborted: false });
  await tick();
  assert.equal(events.find((e) => e.type === "text-delta")?.delta, "hello");
  assert.equal(events.some((e) => e.type === "tool-started" && e.name === "bash"), true);
  assert.deepEqual(events.filter((e) => e.type === "turn-completed").map((e) => e.outcome), ["completed"]);

  await adapter.interrupt();
  assert.equal(tr.sent.some((m) => m.type === "abort"), true);
  tr.receive({ type: "agent_end", messages: [{ role: "assistant", stopReason: "aborted" }] });
  tr.receive({ type: "agent_settled", aborted: true });
  assert.equal(events.filter((e) => e.type === "turn-completed").at(-1)?.outcome, "interrupted");
  await adapter.close();
});

test("Cursor rejects missing or mismatched identities before sending", async () => {
  const tr = new FakeTransport();
  tr.onSent = (m) => tr.reply(m.id, m.method === "session/load" ? {sessionId:"other"} : {});
  const adapter = await CursorAdapter.start({transport:tr,cwd:"/work"});
  await assert.rejects(adapter.openSession(), /未确认会话身份/);
  await assert.rejects(adapter.openSession("expected"), /未确认会话身份/);
  await assert.rejects(adapter.send("no"), /no Cursor session/);
  assert.ok(!tr.sent.some(m=>m.method === "session/prompt"));
  await adapter.close();
});

test("Cursor adapter: ACP initialize, session list/new/load, prompt chunks and cancel", async () => {
  const tr = new FakeTransport();
  const events: AgentEvent[] = [];
  let promptId: number | string | null = null;
  tr.onSent = (m) => {
    if (m.method === "initialize") tr.reply(m.id, { agentInfo: { name: "cursor", version: "2026" }, protocolVersion: 1 });
    else if (m.method === "session/list") tr.reply(m.id, { sessions: [{ sessionId: "s1", title: "Old", updatedAt: "2026-01-01T00:00:00Z" }] });
    else if (m.method === "session/new") tr.reply(m.id, { sessionId: "s2", models: {availableModels: [{modelId:"auto"}]} });
    else if (m.method === "session/set_model") tr.reply(m.id, {});
    else if (m.method === "session/load") tr.reply(m.id, {});
    else if (m.method === "session/prompt") promptId = m.id;
  };
  const adapter = await CursorAdapter.start({ transport: tr, cwd: "/work" });
  adapter.onEvent((event) => events.push(event));
  assert.equal(tr.sent[0].jsonrpc, "2.0");
  assert.equal((await adapter.listSessions())[0]!.id, "s1");
  assert.deepEqual(await adapter.openSession("s1"), { sessionId: "s1" });
  assert.equal(tr.sent.find((m) => m.method === "session/load")?.params.sessionId, "s1");
  assert.deepEqual(await adapter.openSession(), { sessionId: "s2" });
  assert.deepEqual(await adapter.listModels(), [{id:"auto",name:"auto"}]);
  await adapter.setModel("auto");
  assert.deepEqual(tr.sent.at(-1).params, {sessionId:"s2", modelId:"auto"});
  tr.receive({jsonrpc:"2.0",method:"session/update",params:{sessionId:"s1",update:{sessionUpdate:"agent_message_chunk",content:{text:"wrong"}}}});

  assert.deepEqual(await adapter.send("hi"), { accepted: true });
  assert.equal(promptId !== null, true);
  tr.receive({jsonrpc:"2.0",method:"session/update",params:{sessionId:"s2",update:{sessionUpdate:"agent_thought_chunk",content:{text:"thinking"}}}});
  tr.receive({ jsonrpc: "2.0", method: "session/update", params: { sessionId: "s2", update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "yo" } } } });
  tr.receive({ jsonrpc: "2.0", method: "session/update", params: { sessionId: "s2", update: { sessionUpdate: "tool_call", toolCallId: "t1", title: "read", status: "pending" } } });
  tr.receive({ jsonrpc: "2.0", id: promptId, result: { stopReason: "end_turn" } });
  await tick();
  assert.equal(events.find((e) => e.type === "text-delta")?.delta, "yo");
  assert.equal(events.find((e) => e.type === "thinking-delta")?.delta, "thinking");
  assert.equal(events.some((e) => e.type === "tool-started" && e.callId === "t1"), true);
  assert.equal(events.some((e) => e.type === "turn-completed"), true);

  await adapter.interrupt();
  assert.deepEqual(tr.sent.find((m) => m.method === "session/cancel")?.params, { sessionId: "s2" });
  await adapter.close();
});


test("provider capabilities match the adapter methods they expose", async () => {
  const mk = async () => {
    const tr = new FakeTransport();
    tr.onSent = (m) => {
      if (m.method === "initialize") tr.reply(m.id, { userAgent: "codex/test" });
      else if (m.jsonrpc === "2.0" && m.method === "initialize") tr.reply(m.id, { protocolVersion: 1 });
      else if (m.type === "get_state") queueMicrotask(() => tr.receive({ id: m.id, type: "response", command: "get_state", success: true, data: {} }));
    };
    return tr;
  };
  const cTr = await mk();
  const codex = await CodexAdapter.start({ transport: cTr, cwd: "/work" });
  const cc = codex.capabilities();
  assert.equal(cc.models, typeof codex.setModel === "function");
  assert.equal(cc.thinking, typeof codex.setThinking === "function");
  assert.equal(cc.goals, typeof codex.goal === "function");
  assert.equal(cc.approvals, typeof codex.answer === "function");
  await codex.close();
  const pTr = await mk();
  const pi = await PiAdapter.start({ transport: pTr, cwd: "/work" });
  const pc = pi.capabilities();
  assert.equal(pc.models, typeof pi.setModel === "function");
  assert.equal(pc.thinking, typeof pi.setThinking === "function");
  assert.equal(pc.plans, typeof (pi as any).goal === "function");
  assert.equal(pc.asks, true);
  assert.equal(pc.approvals, false);
  await pi.close();
  const uTr = await mk();
  const cursor = await CursorAdapter.start({ transport: uTr, cwd: "/work" });
  const uc = cursor.capabilities();
  assert.equal(uc.models, typeof (cursor as any).setModel === "function");
  assert.equal(uc.plans, typeof (cursor as any).goal === "function");
  assert.equal(uc.approvals, typeof cursor.answer === "function");
  await cursor.close();
});
