import { readFile } from 'node:fs/promises';
import { crc32, deflateSync } from 'node:zlib';

function sampleImage(red) {
    const u32=n=>{ const b=Buffer.alloc(4); b.writeUInt32BE(n); return b; };
    const chunk=(type,data)=>{
        const body=Buffer.concat([Buffer.from(type),data]);
        return Buffer.concat([u32(data.length),body,u32(crc32(body))]);
    };
    const header=Buffer.concat([u32(160),u32(100),Buffer.from([8,2,0,0,0])]);
    const row=Buffer.concat([Buffer.of(0),Buffer.alloc(480,Buffer.from([red,135,235]))]);
    const data=deflateSync(Buffer.concat(Array(100).fill(row)));
    return 'data:image/png;base64,'+Buffer.concat([Buffer.from('89504e470d0a1a0a','hex'),
        chunk('IHDR',header),chunk('IDAT',data),chunk('IEND',Buffer.alloc(0))]).toString('base64');
}

const demo = JSON.parse(await readFile(new URL('../../protocol/demo.json', import.meta.url), 'utf8'));
export const statuses = ['idle', 'working', 'blocked', 'done', 'error', 'unknown', 'finished'];
export const records = ['message', 'stream', 'thinking', 'tool', 'diff', 'approval', 'question',
    'attachment', 'queue', 'terminal', 'partial-line', 'truncate', 'rotate', 'resume'];

export function scene(fixture) {
    const snapshot = structuredClone(demo);
    const { machines, sessions } = snapshot;
    const first = sessions[0];
    const backendOnly = [];
    function record(kind, text, count = 1) {
        if (!first.capabilities.includes('timeline')) first.capabilities.push('timeline');
        backendOnly.push({ kind, text, count, machineId: first.machineId, sessionId: first.id });
    }
    switch (fixture) {
        case 'reference': {
            const projects=['管理后台','API 服务','旧版客户端','桌面工具','组件库','发布脚本'];
            const titles=['订单列表的分页与筛选','排查支付接口超时','审查旧版客户端启动流程','补充筛选条件的测试','错误码与重试策略','整理依赖升级清单','修复登录页表单校验','修复 Windows 路径引用','初始化工程','发布前回归测试'];
            sessions.splice(0,1,...titles.map((title,i)=>({id:`demo-${i}`,machineId:'local',title,
                cwd:'C:\\project\\'+projects[[0,1,2,0,1,2,0,3,4,5][i]],time:i?`${String(18-i).padStart(2,'0')}:39`:'刚刚',
                agent:i===6?'cursor':i%2?'pi':'codex',status:'idle',capabilities:['send','put']})));
            break;
        }
        case 'multi-machine':
        case 'same-id':
            break;
        case 'empty':
            sessions.length = 0;
            break;
        case 'single':
            machines.length = sessions.length = 1;
            break;
        case 'same-cwd':
            sessions.push({ ...first, id: 't2', title: 'Pi · 并行任务', status: 'idle' });
            break;
        case 'projects':
            sessions.push({...first,id:'t3',cwd:'C:\\project\\client',title:'Client',status:'idle'});
            break;
        case 'offline':
            machines[1].online = false;
            break;
        case 'many-sessions':
            for (let i = 2; i <= 500; i++) {
                sessions.push({ ...first, id: `t${i}`, title: `Task ${i}`, status: statuses[i % 6] });
            }
            break;
        case 'long-title':
            first.title = '中文 / layout / '.repeat(64);
            break;
        case 'no-capabilities':
            for (const s of sessions) s.capabilities = [];
            break;
        case 'approval':
        case 'question':
            first.status = 'blocked';
            record(fixture, fixture === 'approval' ? '允许写入模拟文件？' : '选择测试分支');
            break;
        case 'media':
            for(const color of [40,170]) {
                record('image','预览');
                backendOnly.at(-1).image=sampleImage(color);
            }
            break;
        case 'selection':
            for(const name of ['甲','乙','丙']) record('message',name.repeat(100));
            break;
        case 'paged-chat':
            record('message','History',300);
            break;
        case 'benchmark':
            record('message','History',5000);
            break;
        case 'long-chat':
        case 'long-history':
            record('message', 'Fixture message', 10000);
            break;
        case 'long-reply':
        case 'streaming':
            record('stream', 'x'.repeat(100 * 1024));
            break;
        case 'rich-chat':
            record('user','检查项目并说明本次修改。');
            record('thinking','对照现有配置与测试。');
            record('tool','node --test');
            record('result','12 tests passed');
            record('diff','@@ -1 +1 @@\n-old\n+new');
            record('message','已完成 **12 项测试**。\n\n```ts\nconst ready = true;\n```');
            break;
        default:
            if (statuses.includes(fixture)) first.status = fixture;
            else if (records.includes(fixture)) record(fixture, `Test ${fixture}`);
            else throw new Error('Unknown fixture');
    }
    return { fixture, snapshot, backendOnly };
}
