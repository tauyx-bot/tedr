export function coreEnvironment(session:string, source:NodeJS.ProcessEnv=process.env) {
    if (!session.trim() || (session==='default' && source.TEDR_DESKTOP_CORE!=='default')) {
        throw Error('Expected an isolated session or an explicit desktop launch');
    }
    const env: NodeJS.ProcessEnv={...source};
    for (const key of Object.keys(env)) {
        if (/^(TEDR_|HC_(SESSION|SOCKET|TERMINAL_SOCKET|TERMINAL_ID)$)/i.test(key)) delete env[key];
    }
    if (session!=='default') env.HC_SESSION=session;
    return env;
}
