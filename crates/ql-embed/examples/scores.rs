fn main() {
    let r = ql_embed::Reranker::load(ql_embed::models::reranker(), 256).unwrap();
    let q = "my network share says stale file handle";
    let docs = [
        "nfs-debug: Diagnose and fix NFS client and server problems: stale file handles, permission denied, hanging mounts.",
        "network-diagnostics: Diagnose network connectivity: DNS resolution, routing, latency, packet loss.",
        "docker-compose: Run and manage multi-container applications with Docker Compose.",
        "Knead the dough for ten minutes and let it rest.",
    ];
    let t = std::time::Instant::now();
    let s = r.score(q, &docs).unwrap();
    println!("{:?} for 4 pairs", t.elapsed());
    for (d, s) in docs.iter().zip(s) {
        println!("{s:>7.2}  {}", &d[..d.len().min(60)]);
    }
}
