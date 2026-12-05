use ort::session::Session;
use ort::value::Tensor;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let env = ort::init().with_name("probe").build()?;
    let m = dirs::data_local_dir().unwrap().join("qwenlake/models");
    for (dir, file) in [
        ("cross-encoder__ettin-reranker-68m-v1", "onnx/model_quint8_avx2.onnx"),
        ("onnx-community__granite-embedding-english-r2-ONNX", "onnx/model_quantized.onnx"),
        ("Alibaba-NLP__gte-modernbert-base", "onnx/model_int8.onnx"),
    ] {
        let t0 = Instant::now();
        let mut s = Session::builder(&env)?.with_intra_threads(4).map_err(|e| anyhow::anyhow!("{e}"))?.commit_from_file(m.join(dir).join(file))?;
        println!("== {dir} (load {:?})", t0.elapsed());
        for i in s.inputs() {
            println!("  in  {} {:?}", i.name(), i.dtype());
        }
        for o in s.outputs() {
            println!("  out {} {:?}", o.name(), o.dtype());
        }
        let tok = tokenizers::Tokenizer::from_file(m.join(dir).join("tokenizer.json")).map_err(|e| anyhow::anyhow!("{e}"))?;
        let text = "How do I fix a stale NFS file handle after the export was recreated on the server? ".repeat(6);
        let enc = tok.encode(text.as_str(), true).map_err(|e| anyhow::anyhow!("{e}"))?;
        let n = enc.get_ids().len();
        let ids: Vec<i64> = enc.get_ids().iter().map(|&x| x as i64).collect();
        let mask: Vec<i64> = enc.get_attention_mask().iter().map(|&x| x as i64).collect();
        for batch in [1usize, 16] {
            let ids_b: Vec<i64> = ids.iter().cycle().take(n * batch).copied().collect();
            let mask_b: Vec<i64> = mask.iter().cycle().take(n * batch).copied().collect();
            let t = Instant::now();
            let out = s.run(ort::inputs![
                "input_ids" => Tensor::from_array(([batch, n], ids_b))?,
                "attention_mask" => Tensor::from_array(([batch, n], mask_b))?,
            ])?;
            let (shape, data) = out[0].try_extract_tensor::<f32>()?;
            println!("  batch {batch} × {n} tokens: {:?} → shape {:?} first {:?}", t.elapsed(), shape, &data[..3]);
        }
    }
    Ok(())
}
