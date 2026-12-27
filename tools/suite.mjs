import assert from 'node:assert/strict';
import { writeFile, readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

export function inspect(tree, id) {
  const node = tree.nodes.find(n => n.id === id);
  assert(node, `missing element: ${id}`);
  return node;
}

export function layout(tree) {
  const { width, height, nodes } = tree;
  assert.equal(Math.round(width*tree.scale),1920,'desktop physical width');
  assert.equal(Math.round(height*tree.scale),1182,'client area below native titlebar');
  assert.equal(tree.theme.toLowerCase(), 'light');
  assert.equal(new Set(nodes.map(n => n.id)).size, nodes.length, 'duplicate element id');
  const near = (v, target, what) => assert(Math.abs(v-target) <= 1, `${what}: ${v} != ${target}`);
  const nav = inspect(tree,'nav');
  const main = inspect(tree,'main');
  near(nav.width, 264, 'sidebar');
  near(nav.x, 0, 'sidebar left');
  near(main.x, nav.width, 'content left');
  near(main.x + main.width, width, 'content right');
  for (const n of nodes) {
    if(n.id.startsWith('session:')&&(n.clipped||!n.visible))continue; // Sidebar is a scrollport.
    assert(n.visible && !n.clipped && n.width > 0 && n.height > 0, `hidden or clipped: ${n.id}`);
    assert(n.x >= -1 && n.y >= -1 && n.x+n.width <= width+1 && n.y+n.height <= height+1, `outside: ${n.id}`);
  }
  const items = nodes.filter(n=>/^(machine|session):/.test(n.id)).sort((a,b)=>a.y-b.y);
  for (const [i,n] of items.entries()) {
    assert(n.x+n.width <= nav.width+1, `outside sidebar: ${n.id}`);
    if (i) assert(n.y >= items[i-1].y+items[i-1].height-1, `overlap: ${n.id}`);
  }
  if (nodes.some(n => n.id === 'composer')) {
    const box = inspect(tree,'composer');
    const card=inspect(tree,'composer-card');
    near(card.x+card.width/2,main.x+main.width/2,'composer center');
    assert(box.x>=card.x-1 && box.x+box.width<=card.x+card.width+1,'editor outside composer');
    for(const b of nodes.filter(n=>['send','interrupt','run-submit'].includes(n.id))) {
      assert(box.y+box.height<=b.y+1 && b.x+b.width<=card.x+card.width+1,'composer action overlap');
    }
    if (nodes.some(n=>n.id==='welcome')) {
      assert.ok(box.y>height*.32 && box.y<height*.65,'home composer');
      assert.ok(!nodes.some(n=>n.id==='header' || n.id==='run-command'));
      return {width,height,scale:tree.scale,count:nodes.length};
    }
    const header = inspect(tree,'header');
    assert(box.width <= 913 && box.y >= header.y+header.height, 'composer bounds');
    const selected = items.filter(n=>n.id.startsWith('session:') && n.selected);
    assert.equal(selected.length,1,'selection');
    assert.equal(header.text,selected[0].text,'title mismatch');
  }
  return {width,height,scale:tree.scale,count:nodes.length};
}

export async function capture(driver, name, id) {
  const {png} = await driver.call('screenshot', id ? [id] : []);
  const bytes = Buffer.from(png, 'base64');
  assert.equal(bytes.toString('hex',0,8), '89504e470d0a1a0a');
  const file = join(driver.dir, name+'.png');
  await writeFile(file,bytes);
  return {file,width:bytes.readUInt32BE(16),height:bytes.readUInt32BE(20)};
}

export async function run(driver, mode, log) {
  assert(['smoke','all','perf','ui'].includes(mode));
  const dir = driver.dir;
  const report = {mode, dir, steps:[], passed:false};
  const step = async (name, fn) => {
    const start = performance.now();
    const result = await fn();
    const entry = {name, ms:Math.round(performance.now()-start)};
    report.steps.push(entry);
    log(entry);
    return result;
  };
  const save = (name,value) => writeFile(join(dir,name+'.json'),JSON.stringify(value,null,2));
  const has = id => t => t.nodes.some(n => n.id === id);
  try {
    if(mode==='ui') {
      const click=async id=>{await driver.wait(has(id));await driver.call('click',[id]);};
      const shot=async name=>step(name,()=>capture(driver,name));
      await driver.call('fixture',['reference']);
      await driver.wait(has('session:local:demo-0'));
      await click('new-session');
      layout(await driver.wait(has('welcome')));
      await shot('start');
      await click('workspace-picker');
      await shot('project');
      await click('workspace:C:\\project\\管理后台');
      await driver.wait(t=>!has('pick-project')(t)&&inspect(t,'workspace-picker').text==='管理后台');
      await click('agent-trigger');
      await click('agent-codex');
      await click('model-trigger');
      await shot('model');
      await driver.wait(has('model-option:0'));await click('model-option:0');
      const task='订单筛选后列表空白';
      await driver.call('type',['composer',task]);
      await driver.call('key',['Enter']);
      const answer=await driver.wait(has('assistant:row-6'));
      assert.equal(inspect(answer,'user:row-1').text,task);
      assert(!has('interrupt')(answer));
      await driver.wait(t=>t.nodes.some(n=>n.visible&&n.id.startsWith('cw:row-6:')));
      await shot('answer');
      assert(!has('session-status')(answer)&&!has('session-more')(answer));
      await click('model-trigger');await driver.wait(has('model-option:1'));await shot('active-model');
      await click('model-option:1');await driver.wait(t=>inspect(t,'model-trigger').text==='fixture-pro');
      await click('effort-trigger');await driver.wait(has('effort:2'));await shot('active-effort');
      await click('effort:2');await driver.wait(t=>inspect(t,'effort-trigger').text.includes('high'));
      assert(!has('permission-trigger')(answer));
      await click('attach-trigger');await driver.wait(has('plan-mode'));await shot('active-tools');
      await click('plan-mode');await driver.wait(t=>!has('plan-mode')(t));
      await driver.call('inject',['writer','checking']);
      const checking=await driver.wait(has('writer-checking'));
      assert(has('composer')(checking)&&!has('model-trigger')(checking)&&!has('send')(checking));
      await driver.call('type',['composer','test:occupied']);await driver.call('key',['Enter']);
      await shot('checking');
      await driver.call('inject',['writer','writable']);
      const restored=await driver.wait(has('send'));
      assert.equal(inspect(restored,'composer').text.trim(),'test:occupied');
      assert.equal(restored.nodes.filter(n=>n.id.startsWith('user:')).length,1);
      await shot('restored');await click('send');
      const mask=await driver.wait(has('writer-mask'));
      assert(!has('composer')(mask)&&!has('model-trigger')(mask)&&!has('send')(mask));
      assert.equal(mask.nodes.filter(n=>n.id.startsWith('user:')).length,1);
      await shot('occupied');await click('writer-retry');
      await driver.wait(t=>t.nodes.some(n=>n.id==='composer'&&n.text==='test:occupied'));
      await click('process:row-2');
      await click('toggle:row-4');
      await shot('diff');
      const code=await driver.wait(t=>t.nodes.some(n=>n.id.startsWith('cw:row-6:')));
      await click(code.nodes.find(n=>n.id.startsWith('cw:row-6:')).id);
      await step('Cursor launch and resume',async()=>{
        await click('new-session');
        await click('agent-trigger');
        await click('agent-cursor');
        const selected=await driver.wait(t=>inspect(t,'agent-trigger').text==='Cursor');
        assert(!has('permission-trigger')(selected));
        await click('model-trigger');
        await click('model-option:1');
        await driver.wait(t=>inspect(t,'model-trigger').text==='cursor-test');
        await capture(driver,'cursor-new');
        const task='Cursor 模拟会话';
        await driver.call('type',['composer',task]);
        await driver.call('key',['Enter']);
        const tree=await driver.wait(t=>has('assistant:row-6')(t)&&inspect(t,'user:row-1').text===task);
        const id=tree.nodes.find(n=>n.id.startsWith('session:local:')&&n.selected).id;
        await capture(driver,'cursor-answer');
        await click('new-session');
        await driver.wait(has('welcome'));
        await click(id);
        await driver.wait(t=>has('user:row-1')(t)&&inspect(t,'user:row-1').text===task);
        await driver.call('type',['composer','继续']);
        await click('send');
        await click('interrupt');
        await driver.wait(t=>t.nodes.some(n=>n.id==='action-status'&&n.text.includes('已中断')));
      });
      await driver.call('fixture',['media']);
      await click('session:local:t1');
      await driver.wait(has('image:row-2'));
      await shot('photos');
      await click('image:row-1');
      await click('image-next');
      await shot('viewer');
      await click('image-close');
      await driver.call('fixture',['empty']);
      await driver.wait(t=>!has('timeline')(t));
      await driver.call('fixture',['wizard']);
      await click('session:local:t1');
      await driver.wait(has('question-next'));
      await driver.call('type',['composer','保留原草稿']);
      await click('question-option:1');
      await driver.wait(t=>inspect(t,'question-option:1').selected);
      await shot('single-choice');
      await click('question-next');
      await driver.wait(t=>inspect(t,'question-option:0').text==='类型检查');
      await click('question-option:0');await click('question-option:1');
      await driver.wait(t=>inspect(t,'question-option:0').selected&&inspect(t,'question-option:1').selected);
      await shot('multiple-choice');
      await click('question-next');await driver.wait(has('question-text'));
      await shot('free-answer');await click('question-next');
      const answered=await driver.wait(t=>!has('question-next')(t)&&has('send')(t));
      assert.equal(inspect(answered,'composer').text,'保留原草稿');
      report.passed=true;
      return report;
    }
    await driver.call('fixture',['multi-machine']);
    const machine=async id=>{
      await driver.call('click',['machine-trigger']);
      await driver.wait(has('machine:'+id));
      await driver.call('click',['machine:'+id]);
    };
    await driver.wait(has('machine-trigger'));
    await machine('local');
    const tree = await driver.wait(has('session:local:t1'));
    await save('layout',tree);
    report.layout = await step('desktop',()=>layout(tree));
    report.image = await step('screenshot',()=>capture(driver,'screenshot'));
    assert(Math.abs(report.image.width - tree.width*tree.scale) <= 1, 'PNG width vs scale');
    assert(Math.abs(report.image.height - tree.height*tree.scale) <= 1, 'PNG height vs scale');
    await step('selection',async()=>{
      await machine('linux');
      await driver.wait(has('session:linux:t1'));
      await driver.call('click',['session:linux:t1']);
      await driver.wait(t=>inspect(t,'session:linux:t1').selected);
    });
    const text = '你好，自动化测试 👋 '+Date.now();
    const typed = t=>t.nodes.some(n=>n.id==='composer' && n.text.includes(text));
    await step('input', async()=>{
      await driver.call('click',['composer']);
      await driver.call('type',['composer',text]);
      layout(await driver.wait(typed));
      await capture(driver,'input');
      await capture(driver,'composer','composer');
      await machine('local');
      await driver.wait(t=>has('session:local:t1')(t) && !typed(t));
    });
    if (mode === 'perf') {
      assert.equal(driver.env.TEDR_TEST_RELEASE,'1','Set TEDR_TEST_RELEASE=1 and build release with automation');
      const values={switch:[],input:[],scroll:[]};
      await driver.call('fixture',['same-cwd']);
      await driver.wait(has('session:local:t2'));
      for(let i=0;i<30;i++) {
        const id='session:local:t'+(i%2===0?2:1);
        values.switch.push((await driver.call('click',[id])).drawMs);
        assert.ok(inspect(await driver.call('tree'),id).selected);
        const before=inspect(await driver.call('tree'),'composer').text;
        values.input.push((await driver.call('type',['composer','测'])).drawMs);
        assert.equal(inspect(await driver.call('tree'),'composer').text.length,before.length+1);
      }
      await driver.call('fixture',['benchmark']);
      await driver.wait(t=>t.timelineRows===5000 && has('assistant:row-5000')(t));
      for(let i=0;i<30;i++) values.scroll.push((await driver.call('scroll',['timeline','240'])).drawMs);
      assert.ok(!(await driver.call('tree')).nodes.some(n=>n.id==='assistant:row-5000' && n.visible));
      await driver.call('fixture',['empty']);
      await driver.wait(t=>!has('timeline')(t));
      await driver.call('fixture',['rich-chat']);
      await driver.wait(has('assistant:row-6'));
      values.stream=[];
      for(let size=3200;size<=102400;size+=3200){
        await driver.call('inject',['stream-size',String(size)]);
        const deadline=performance.now()+4000;
        let metrics;
        do {
          metrics=await driver.call('metrics');
          if (performance.now()>deadline) throw Error(`Missing ${size} byte update`);
        } while(metrics.lastBatch[0]!==size);
        values.stream.push(metrics.lastBatch[1]+metrics.drawMs);
      }
      await driver.wait(t=>t.nodes.some(n=>n.role==='listitem' && n.visible && n.text.endsWith('!')));
      report.streamMaxMs=Math.max(...values.stream);
      report.p95={};
      for(const [key,series] of Object.entries(values)) {
        assert.ok(series.every(v=>Number.isFinite(v) && v>0));
        report.p95[key]=series.toSorted((a,b)=>a-b)[Math.ceil(series.length*.95)-1];
      }
      await save('draw-samples',values);
      assert.ok(report.p95.switch<=50 && report.p95.input<=33 && report.p95.scroll<=16 && report.streamMaxMs<=16,JSON.stringify(report.p95));
    }
    if (mode === 'all') {
      await step('restart and restore',async()=>{
        const end = Date.now()+5000;
        while (!(await readFile(join(dir,'fixture-drafts.json'),'utf8').catch(()=> '')).includes(text)) {
          if (Date.now()>end) throw Error('draft not persisted');
          await delay(30);
        }
        await driver.call('restart');
        await machine('linux');
        await driver.wait(typed);
      });
      await step('connection recovery',async()=>{
        await driver.call('fault',['backend-crash']);
        await driver.call('restart-backend');
        await driver.wait(typed);
      });
      await step('long input',async()=>{
        await driver.call('type',['composer','长文本 abc 123 '.repeat(100)]);
        layout(await driver.wait(t=>inspect(t,'composer').text.length>900));
        await capture(driver,'long-input');
      });
      await step('long title',async()=>{
        await machine('local');
        await driver.call('fixture',['long-title']);
        layout(await driver.wait(t=>t.nodes.some(n=>n.id==='header' && n.text.length>300)));
        await capture(driver,'long-title');
      });
      await step('same directory',async()=>{
        await driver.call('fixture',['same-cwd']);
        await driver.wait(has('session:local:t2'));
        await driver.call('click',['session:local:t2']);
        layout(await driver.wait(t=>inspect(t,'session:local:t2').selected));
      });
      await step('project and desktop preferences',async()=>{
        await driver.call('fixture',['projects']);
        await driver.call('click',['add-project']);
        await driver.call('type',['nav-input','C:\\project\\client']);
        await driver.call('click',['edit-accept']);
        const project='project:local:C:\\project\\client';
        await driver.wait(has(project));
        await driver.call('click',['new:'+project]);
        await driver.wait(t=>inspect(t,'workspace-picker').text==='client');
        await driver.call('click',[project]);
        await driver.wait(t=>!has('project-session:local:t3')(t));
        await driver.call('click',[project]);
        await driver.wait(t=>t.nodes.some(n=>n.id==='project-session:local:t3'&&n.visible&&!n.clipped));
        await driver.call('click',['project-session:local:t3']);
        await driver.call('click',['settings']);
        const nextFont=String(Number(inspect(await driver.wait(has('font-size')),'font-size').text)+1);
        await driver.call('click',['font-up']);
        await driver.wait(t=>inspect(t,'font-size').text===nextFont);
        await capture(driver,'project');
        await driver.call('restart');
        await driver.wait(t=>t.nodes.some(n=>n.id==='session:local:t3' && n.selected));
        await driver.call('click',['settings']);
        const restored=await driver.wait(t=>t.nodes.some(n=>n.id==='font-size' && n.text===nextFont));
        assert.equal(inspect(restored,'header').text,'Client');
        await driver.call('click',['font-down']);
        await driver.call('click',['settings']);
      });
      await step('empty',async()=>{
        await driver.call('fixture',['empty']);
        layout(await driver.wait(has('welcome')));
      });
      const notice = text => t=>t.nodes.some(n=>n.id==='action-status' && n.text.includes(text));
      let session;
      await step('new session',async()=>{
        await driver.call('click',['new-session']);
        await driver.call('click',['add-project']);
        await driver.wait(has('nav-input'));
        await capture(driver,'project-dialog');
        await driver.call('type',['nav-input','C:\\project\\test']);
        await driver.call('click',['edit-accept']);
        await driver.wait(t=>!has('nav-input')(t)&&inspect(t,'workspace-picker').text==='test');
        await driver.call('click',['agent-trigger']);
        await driver.wait(has('agent-codex'));
        await driver.call('click',['agent-codex']);
        await driver.call('click',['model-trigger']);await driver.wait(has('model-option:0'));await driver.call('click',['model-option:0']);
        await driver.call('type',['composer','Fixture']);
        await capture(driver,'new-session');
        await driver.call('key',['Enter']);
        const tree=await driver.wait(t=>has('header')(t) && !has('welcome')(t));
        session=inspect(tree,'header').text;
        assert.equal(session,'Fixture');
        layout(tree);
      });
      await step('failed send restores draft',async()=>{
        await driver.call('type',['composer','test:failure']);
        await driver.call('click',['send']);
        const failed=await driver.wait(notice('失败'));
        assert.equal(inspect(failed,'composer').text,'test:failure');
        await driver.call('type',['composer',' retry']);
        await driver.call('click',['send']);
        const submitted=await driver.wait(t=>inspect(t,'composer')?.text===''&&!notice('失败')(t));
        assert.equal(inspect(submitted,'composer').text,'');
        await capture(driver,'submitted');
      });
      await step('interrupt confirmation',async()=>{
        await driver.call('inject',['status','unknown']);
        await driver.wait(t=>t.status==='unknown' && inspect(t,'header').text===session);
        await driver.call('click',['interrupt']);
        await driver.wait(has('interrupt-confirm'));
        await capture(driver,'interrupt-confirm');
        await driver.call('click',['interrupt-confirm']);
        await driver.wait(notice('已中断'));
      });
      await step('timeline disclosure',async()=>{
        await driver.call('fixture',['empty']);
        await driver.wait(t=>!has('timeline')(t));
        await driver.call('fixture',['rich-chat']);
        await driver.wait(has('assistant:row-6'));
        await delay(200);
        await driver.call('click',['process:row-2']);
        for(const id of ['toggle:row-3']) { // the diff of the same call is shown inside it
          await driver.wait(has(id));
          await driver.call('click',[id]);
          await driver.wait(t=>inspect(t,id).selected);
        }
        await capture(driver,'timeline');
      });
      await step('stream replaces one entry',async()=>{
        for(const chunk of ['part','complete']) {
          await driver.call('inject',['stream','local','t1',chunk]);
          const updated=await driver.wait(t=>t.nodes.some(n=>n.id==='assistant:live-stream' && n.text===chunk));
          assert.equal(updated.nodes.filter(n=>n.id==='assistant:live-stream').length,1);
        }
      });
      await step('image preview',async()=>{
        await driver.call('fixture',['empty']);
        await driver.wait(t=>!has('timeline')(t));
        await driver.call('fixture',['media']);
        await driver.wait(has('image:row-2'));
        await driver.call('click',['image:row-1']);
        await driver.wait(has('image-next'));
        await driver.call('click',['image-next']);
        await driver.wait(has('image-previous'));
        await capture(driver,'viewer');
        await driver.call('click',['image-close']);
        await driver.wait(t=>!has('image-viewer')(t));
      });
      await step('cross message selection',async()=>{
        await driver.call('fixture',['empty']);
        await driver.wait(t=>!has('timeline')(t));
        await driver.call('fixture',['selection']);
        await driver.wait(has('assistant:row-3'));
        await driver.call('drag',['assistant:row-1','assistant:row-3']);
        await driver.wait(t=>t.selection?.includes('甲') && t.selection.includes('乙'.repeat(100)) && t.selection.includes('丙'));
        await capture(driver,'selection');
      });
      await step('earlier pages',async()=>{
        await driver.call('fixture',['empty']);
        await driver.wait(t=>!has('timeline')(t));
        await driver.call('fixture',['paged-isolated']);
        await driver.wait(has('session:local:paging'));
        await driver.call('click',['session:local:paging']);
        await driver.wait(has('assistant:row-300'));
        for(const id of [201,101,1]) {
          const target=`assistant:row-${id}`;
          let anchor;
          const deadline=Date.now()+8000;
          while(Date.now()<deadline) {
            await driver.call('scroll',['timeline','240']);
            anchor=(await driver.call('tree')).nodes.find(n=>n.id===target && n.visible);
            if(anchor) break;
          }
          assert.ok(anchor,`Could not reach ${target}`);
          if(id>1) {
            const settled=await driver.wait(t=>has(target)(t) && t.timelineRows>=401-id);
            assert.ok(Math.abs(inspect(settled,target).y-anchor.y)<2,`scroll anchor shifted at ${id}`);
          }
        }
      });
      await step('virtual history',async()=>{
        await driver.call('fixture',['empty']);
        await driver.wait(t=>!has('timeline')(t));
        await driver.call('fixture',['paged-chat']);
        const tail=await driver.wait(has('assistant:row-300'));
        assert.ok(tail.nodes.filter(n=>n.role==='listitem').length<150);
        await driver.call('scroll',['timeline','2400']);
        await driver.wait(t=>!t.nodes.some(n=>n.id==='assistant:row-300' && n.visible));
        await capture(driver,'history');
      });
      await driver.call('fixture',['multi-machine']);
      await driver.wait(has('composer'));
    }
    report.passed = true;
  } catch (error) {
    report.error = error.message;
    await driver.call('tree').then(t=>save('failure-layout',t)).catch(()=>{});
    await capture(driver,'failure').catch(()=>{});
  }
  await save('performance',{commandTimings:report.steps,renderer:await driver.call('metrics').catch(()=>null)});
  await save('report',report);
  if (!report.passed) throw Error(`${report.error}; ${dir}`);
  return report;
}
