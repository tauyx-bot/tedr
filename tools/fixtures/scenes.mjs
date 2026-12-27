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
        case 'recent-0':case 'recent-19':case 'recent-20':case 'recent-21':case 'recent-45':{
            const count=Number(fixture.split('-')[1]);
            snapshot.projects=[{machine:'local',path:'C:\\project\\tedr',name:'tedr',favorite:true,collapsed:false}];
            snapshot.sessions=Array.from({length:count},(_,n)=>({...first,id:`r${n}`,agent:n%2?'pi':'codex',title:`会话 ${n}`,cwd:n<2?'C:\\project\\tedr':'C:\\project\\other',updatedAt:count-n,status:'idle',time:`${n+1} 分钟前`,capabilities:['timeline','send']}));
            break;
        }
        case 'reference': {
            const projects=['管理后台','API 服务','旧版客户端','桌面工具','组件库','发布脚本'];
            snapshot.projects=projects.slice(0,2).map((name,i)=>({machine:'local',name,path:'C:\\project\\'+name,collapsed:i===1,favorite:false}));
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
        case 'wizard':
            first.status='blocked';first.capabilities=['timeline','choose'];
            first.questionnaire={id:'test-form',questions:[
                {id:'target',question:'部署到哪个环境？',options:['开发环境','测试环境']},
                {id:'checks',question:'需要执行哪些检查？',multiSelect:true,options:['类型检查','单元测试']},
                {id:'note',question:'填写备注',options:[],allowOther:true,prefill:'仅使用模拟数据'}
            ]};
            record('question','请确认部署范围');break;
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
        case 'fold-review':
            first.status='idle';
            record('user','查看这次修改');
            record('tool','src/main.rs');
            record('result','已读取文件');
            record('message','```rust\n'+Array.from({length:32},(_,i)=>`let value_${i} = ${i};`).join('\n')+'\n```');
            record('message','说明',30);
            break;
        case 'reading-review':
            first.status='idle';
            record('user','筛选以后，第二页为什么是空的？');
            record('message','筛选缩小了结果范围，列表却保留了之前的页码。先把页码重置为 **第一页**，再读取数据。');
            record('user','给我一个例子，再列出验证方法。');
            record('message','## 修改筛选条件\n\n把页码和筛选条件放在同一次更新里，避免中间状态触发重复请求。\n\n```ts\nconst query = { status, page: 1 };\nawait fetchOrders(query);\n```\n\n| 场景 | 预期结果 |\n| --- | --- |\n| 切换状态 | 从第一页加载 |\n| 返回上一页 | 保留筛选条件 |\n\n```sql\nSELECT * FROM orders WHERE status = ? LIMIT 20;\n```\n\n> 需要同时验证空结果和最后一页。');
            break;
        case 'error-review':
            first.status='error';
            record('user','检查配置文件');
            record('approval','是否允许读取项目中的配置文件？');
            record('question','使用开发环境还是测试环境？');
            record('notice','配置文件读取失败：文件不存在。');
            break;
        case 'own-turn':
            first.status='idle';first.agent='codex';first.capabilities=['timeline','send','interrupt','put'];
            record('message','前面的回复',45);
            break;
        case 'selection':
            first.id='selection';
            for(const name of ['甲','乙','丙']) record('message',name.repeat(100));
            break;
        case 'paged-isolated':
            first.id='paging';
            record('message','History',300);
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
