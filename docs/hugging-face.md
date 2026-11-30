# Hugging Face downloads

Open **Tasks → Hugging Face**. Choose **Models** or **Datasets**, search by name, or enter a repository ID such as `owner/model` and select **Open repository**. Repository, tree, blob, and resolve links are supported. A link's revision and file/folder selection are retained; the loaded repository commit pins every queued file.

Review the file list and known sizes before downloading. GGUF variants keep split weight files together and recommend Q4_K_M when available. The suggested selection includes a vision companion when present. Other model repositories prefer safetensors over duplicate PyTorch weights. Dataset suggestions include all files except `.gitattributes`. You can change every checkbox.

**Download checked** starts the dedicated Hugging Face queue. **Add to queue** leaves it waiting. These are regular Swoopdl downloads, using the same network route, proxy, DNS, connection limits, pause/resume controls, and checksum engine. Existing identical queue entries are skipped. Occupied or conflicting destinations are reported without overwriting or renaming model files. Destination checks run in a background worker and a cancelled preparation cannot add jobs later.

## Access and mirrors

Expand **Server, access token and revision** to change the HTTPS Hub origin, select `hf-mirror.com`, set a revision, or supply a read token. `HF_ENDPOINT` supplies the initial server when no server has been saved.

Tokens entered here stay in memory for the session and are associated with the selected origin. At startup, the official server also reads `HF_TOKEN`, `HUGGING_FACE_HUB_TOKEN`, or the token saved by `hf auth login` (`HF_TOKEN_PATH`, `HF_HOME`, or the standard cache location). Local official credentials are never automatically supplied to a mirror. Supply a token explicitly for a mirror only if you trust it. Redirected download requests to another origin lose authorization through Swoopdl's existing engine rules. Metadata requests do not follow redirects.

Gated repositories still require the user's approval of the publisher's access terms on Hugging Face. Queued authenticated downloads ask for a token again after restart unless a local official credential is available. Download records contain origin, repository commit, relative path, expected checksum, and whether authentication is required; they contain no token. Server and folder preferences persist separately from credentials.

## Verification and folders

Files with published LFS SHA-256 metadata are verified automatically when the download finishes. The file list identifies files without a published SHA-256; their Git blob IDs are not treated as file SHA-256 hashes. A checksum mismatch remains a download failure and preserves resumable data through the existing engine behavior.

Normal destinations preserve `publisher/repository/relative/file` below the chosen root. Datasets use `datasets/publisher/repository/relative/file`.

Enable **LM Studio** to select its models folder (`~/.lmstudio/models`, or the existing legacy `~/.cache/lm-studio/models`). You can browse to a custom models root. This layout accepts GGUF models only and writes `publisher/repository/file.gguf`, including every selected shard. Conflicting basenames are rejected. It downloads files into LM Studio's folder; it does not launch LM Studio or load models automatically.

Search shows up to 30 matches. Repository metadata is limited to 32 MiB and 100,000 entries; an oversized response fails visibly. A queue batch is limited to 10,000 files. API requests have a 30-second timeout. No model weight downloads or account changes happen merely by opening the browser.

The feature behavior was informed by [Prism Download Manager's MIT-licensed Hugging Face integration](https://github.com/FortoGraphy/prism-download-manager/blob/714406edd97159b9407f4f9addbbd1d16bceda07/crates/prism-core/src/huggingface.rs). The implementation uses Swoopdl's native egui interface, queue, network configuration, and download engine.
