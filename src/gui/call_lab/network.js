"use strict";

const callNetwork = (() => {
    const publicStun = "stun:stun.l.google.com:19302";
    const turnAddress = /^(turns?):(\[[0-9a-f:.]+\]|[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?)(?::([0-9]{1,5}))?(?:\?transport=(udp|tcp))?$/i;

    function config(mode, form) {
        if (mode === "lan") return { iceServers: [] };
        if (mode === "internet") return { iceServers: [{ urls: publicStun }] };
        if (mode !== "relay") throw Error("Select a connection mode.");
        const urls = form.url.trim();
        const username = form.user.trim();
        const credential = form.password;
        const address = turnAddress.exec(urls);
        if (!address || (address[3] && (Number(address[3]) < 1 || Number(address[3]) > 65535))
            || (address[1].toLowerCase() === "turns" && address[4]?.toLowerCase() === "udp")) {
            throw Error("Enter a valid TURN address, such as turns:relay.example.com:443?transport=tcp.");
        }
        if (!username || !credential) throw Error("Enter the TURN username and password.");
        return { iceServers: [{ urls, username, credential }], iceTransportPolicy: "relay" };
    }

    function checkRoutes(mode, sdp) {
        const kinds = [...sdp.matchAll(/^a=candidate:[^\r\n]*\btyp (\w+)/gm)].map(match => match[1]);
        if (mode === "relay" && !kinds.includes("relay")) {
            throw Error("The TURN server did not provide a relay route. Check its address and credentials.");
        }
        if (!kinds.length) throw Error("No network route was found. Check your connection and try again.");
        return mode === "internet" && !kinds.some(kind => kind === "srflx" || kind === "relay")
            ? " Internet discovery found no public route. Use TURN if the call cannot connect." : "";
    }

    async function selectedRoute(pc) {
        const report = await pc.getStats();
        const transport = [...report.values()].find(stat => stat.type === "transport" && stat.selectedCandidatePairId);
        const pair = transport && report.get(transport.selectedCandidatePairId);
        const local = pair && report.get(pair.localCandidateId);
        const remote = pair && report.get(pair.remoteCandidateId);
        if (!local || !remote) return null;
        return local.candidateType === "relay" || remote.candidateType === "relay" ? "relay" : "direct";
    }

    return { config, checkRoutes, selectedRoute };
})();
