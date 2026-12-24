use crate::{
    Error, ManagementClient, OwnerAssertion, ProtectedDir,
    protocol::{export as format, hex, unhex},
};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
};

impl ManagementClient {
    /// Write a completed owner export to a new local directory.
    pub async fn export_directory(&self, path: &str) -> Result<Value, Error> {
        self.export_directory_with(path, None).await
    }

    pub async fn export_directory_signed(
        &self,
        path: &str,
        challenge: [u8; 32],
        signature: Vec<u8>,
    ) -> Result<Value, Error> {
        self.export_directory_with(
            path,
            Some(OwnerAssertion {
                challenge,
                signature,
            }),
        )
        .await
    }

    async fn export_directory_with(
        &self,
        path: &str,
        owner: Option<OwnerAssertion>,
    ) -> Result<Value, Error> {
        let mut output = None;
        let consume = |record: serde_json::Value| -> std::io::Result<()> {
            if record["type"] == "header" {
                output = Some(Output::new(path)?);
                Ok(())
            } else {
                output.as_mut().ok_or_else(invalid)?.record(record)
            }
        };
        match owner {
            Some(owner) => {
                self.export_signed(owner.challenge, owner.signature, consume)
                    .await?
            }
            None => self.export(consume).await?,
        }
        let manifest = output.ok_or_else(invalid)?.finish()?;
        Ok(json!({"directory":path, "export":manifest}))
    }
}

struct Output {
    root: ProtectedDir,
    bodies: ProtectedDir,
    originals: ProtectedDir,
    pending: Option<([u8; 32], usize, Vec<u8>)>,
    original_count: u64,
    missing_count: u64,
    metadata: BufWriter<File>,
    body_count: u64,
    record_count: u64,
}

impl Output {
    fn new(path: &str) -> io::Result<Self> {
        let root = ProtectedDir::create(path)?;
        let bodies = ProtectedDir::create(root.path().join("bodies"))?;
        let originals = ProtectedDir::create(root.path().join("originals"))?;
        let metadata = BufWriter::new(root.create_file("metadata.jsonl")?);
        Ok(Self {
            root,
            bodies,
            originals,
            pending: None,
            original_count: 0,
            missing_count: 0,
            metadata,
            body_count: 0,
            record_count: 0,
        })
    }

    fn record(&mut self, mut record: Value) -> io::Result<()> {
        if record["type"] == "original_chunk" {
            use sha2::{Digest, Sha256};
            let hash =
                unhex::<32>(record["hash"].as_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
            let size = record["size"]
                .as_u64()
                .filter(|s| *s <= crate::protocol::MAX_ORIGINAL_BYTES as u64)
                .ok_or_else(invalid)? as usize;
            let chunk = crate::protocol::unhex_bytes(
                record["hex"].as_str().ok_or_else(invalid)?,
                64 * 1024,
            )
            .map_err(|_| invalid())?;
            let (expected, total, data) =
                self.pending.get_or_insert_with(|| (hash, size, Vec::new()));
            if *expected != hash
                || *total != size
                || record["offset"].as_u64() != Some(data.len() as u64)
                || data.len() + chunk.len() > size
                || (chunk.is_empty() && size != 0)
            {
                return Err(invalid());
            }
            data.extend_from_slice(&chunk);
            if data.len() < size {
                return Ok(());
            }
            if <[u8; 32]>::from(Sha256::digest(&*data)) != hash {
                return Err(invalid());
            }
            let name = hex(&hash);
            self.originals.write_new(&name, data)?;
            self.pending = None;
            self.original_count += 1;
            record = json!({"type":"original","hash":name,"size":size,"file":format!("originals/{name}")});
        } else if self.pending.is_some() {
            return Err(invalid());
        } else if record["type"] == "original_missing" {
            self.missing_count += 1;
        }
        if record["type"] == "body" {
            let id = record["content_id"]
                .as_str()
                .and_then(|id| unhex::<32>(id).ok())
                .ok_or_else(invalid)?;
            let name = format!("{}.txt", hex(&id));
            let object = record.as_object_mut().ok_or_else(invalid)?;
            let text = object.remove("text").ok_or_else(invalid)?;
            self.bodies
                .write_new(&name, text.as_str().ok_or_else(invalid)?.as_bytes())?;
            object.insert("file".into(), json!(format!("bodies/{name}")));
            self.body_count += 1;
        }
        serde_json::to_writer(&mut self.metadata, &record)?;
        self.metadata.write_all(b"\n")?;
        self.record_count += 1;
        Ok(())
    }

    fn finish(mut self) -> io::Result<Value> {
        if self.pending.is_some() {
            return Err(invalid());
        }
        self.metadata.flush()?;
        self.metadata.get_ref().sync_all()?;
        let manifest = json!({
            "format":format::FORMAT, "version":format::VERSION, "scope":format::SCOPE,
            "metadata":"metadata.jsonl", "records":self.record_count, "body_files":self.body_count,
            "original_files":self.original_count,"missing_originals":self.missing_count,
        });
        // Publishing the manifest is the completion point for a new directory.
        self.root
            .replace("manifest.json", &serde_json::to_vec_pretty(&manifest)?)?;
        File::open(self.root.path().parent().ok_or_else(invalid)?)?.sync_all()?;
        Ok(manifest)
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid export record")
}
