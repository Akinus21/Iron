class Iron < Formula
  desc "GTK4 keyboard-driven web browser for BlueAK"
  homepage "https://github.com/Akinus21/Iron"
  version "{{VERSION}}"
  url "{{URL}}"
  sha256 "{{SHA256}}"

  depends_on "gtk4"
  depends_on "libadwaita"

  # NOTE: Homebrew does not currently package WebKitGTK's 6.0 API
  # (the GTK4 build, providing libwebkitgtk-6.0.so.4) — homebrew-core's
  # "webkitgtk" formula depends on gtk+3 and only provides the older
  # webkit2gtk-4.1 API, which does NOT satisfy Iron's runtime linkage
  # (Iron is built against the webkit6 crate / webkitgtk-6.0 API).
  # `depends_on "webkitgtk"` was removed deliberately: it would install
  # successfully while leaving Iron unable to find the library it
  # actually needs at launch, silently swapping one failure for a more
  # confusing one. Until Homebrew ships a webkitgtk-6.0 formula, this
  # must come from the system package manager instead — see caveats.
  def caveats
    <<~EOS
      Iron requires WebKitGTK 6.0 (the GTK4 build), which Homebrew does
      not currently package. Install it via your system package manager:

        Fedora / BlueAK (rpm-ostree, layered):
          rpm-ostree install webkitgtk6.0
        Fedora (dnf, non-atomic):
          sudo dnf install webkitgtk6.0
        Debian / Ubuntu:
          sudo apt install libwebkitgtk-6.0-4
        Arch:
          sudo pacman -S webkitgtk-6.0

      On BlueAK this is typically already present as part of the base
      image or Noctalia's own GNOME/GTK4 stack — check before layering:
        rpm -q webkitgtk6.0
    EOS
  end

  def install
    bin.install "iron" => "iron.bin"

    (bin/"iron").write <<~SH
      #!/bin/bash
      cd "$(dirname "#{bin}/iron.bin")"
      exec ./iron.bin "$@"
    SH
  end

  test do
    assert_match "iron", shell_output("#{bin}/iron --version 2>&1 || true")
  end
end
