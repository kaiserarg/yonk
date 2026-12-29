class Yonk < Formula
  desc "Agent-native semantic merge engine that merges code entity by entity"
  homepage "https://github.com/kaiserarg/yonk"
  url "https://github.com/kaiserarg/yonk/archive/refs/tags/v0.0.1.tar.gz"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"
  license "Apache-2.0"
  head "https://github.com/kaiserarg/yonk.git", branch: "main"

  depends_on "rust" => :build

  def install
    system "cargo", "install", *std_cargo_args(path: "crates/yonk")
    generate_completions_from_executable(bin/"yonk", "completions")
  end

  test do
    base = <<~PYTHON
      def f():
          return 1


      def g():
          return 2
    PYTHON
    (testpath/"base.py").write base
    (testpath/"ours.py").write base.sub("return 1", "return 10")
    (testpath/"theirs.py").write base.sub("return 2", "return 20")

    system bin/"yonk", "merge", "-o", testpath/"out.py",
           testpath/"base.py", testpath/"ours.py", testpath/"theirs.py", "app.py"
    merged = (testpath/"out.py").read
    assert_match "return 10", merged
    assert_match "return 20", merged

    assert_match version.to_s, shell_output("#{bin}/yonk --version")
  end
end
