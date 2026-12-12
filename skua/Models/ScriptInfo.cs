using System.Security.Cryptography;
using Newtonsoft.Json;

namespace Skua.Core.Models.GitHub;

public class ScriptInfo
{
    [JsonProperty("name")] public string Name { get; set; }
    [JsonProperty("description")] public string Description { get; set; }
    [JsonProperty("tags")] public string[] Tags { get; set; }
    [JsonProperty("path")] public string FilePath { get; set; }
    [JsonProperty("size")] public int Size { get; set; }
    [JsonProperty("sha256")] public string? Sha256 { get; set; }
    [JsonProperty("creationDate")] public DateTime? CreationDate { get; set; }
    [JsonProperty("fileName")] public string FileName { get; set; }
    [JsonProperty("downloadUrl")] public string DownloadUrl { get; set; }

    public override string ToString() => FileName;

    public string RelativePath => string.Equals(FilePath, FileName, StringComparison.OrdinalIgnoreCase)
        ? "Scripts/"
        : "Scripts/" + FilePath.Replace(FileName, "");
    public string LocalFile => Path.Combine(ClientFileSources.SkuaScriptsDIR, FilePath);
    public string ManagerLocalFile => LocalFile;
    public bool Downloaded => File.Exists(LocalFile);
    public int LocalSize => LocalCopy is { } file ? (int)file.Length : 0;
    public string? LocalSha256 => DigestOf();

    public bool Outdated
    {
        get
        {
            if (LocalCopy is not { } file)
                return false;
            if ((int)file.Length != Size)
                return true;
            return !string.IsNullOrEmpty(Sha256) && !string.Equals(Sha256, DigestOf(file), StringComparison.OrdinalIgnoreCase);
        }
    }

    private FileInfo? LocalCopy
    {
        get
        {
            var path = LocalFile;
            if (path.Contains('\0'))
                return null;

            var file = new FileInfo(path);
            return file.Exists ? file : null;
        }
    }

    private sealed record Digest(long Length, DateTime Written, string Value);
    private Digest? cached;

    public void InvalidateLocalHash() => cached = null;

    private string? DigestOf(FileInfo? file = null)
    {
        try
        {
            file ??= LocalCopy;
            if (file is null)
                return null;

            var length = file.Length;
            var written = file.LastWriteTimeUtc;
            if (cached is { } prior && prior.Length == length && prior.Written == written)
                return prior.Value;

            using var stream = file.OpenRead();
            var value = Convert.ToHexStringLower(SHA256.HashData(stream));
            cached = new Digest(length, written, value);
            return value;
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException
            or ArgumentNullException or TypeInitializationException)
        {
            return null;
        }
    }
}
