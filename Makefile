.PHONY: help deps doctor _check-desktop-deps run run-colab run-mock build release run-release build-cli release-cli package-deb package-appimage check check-core test-ignored e2e clean

CARGO ?= cargo
SPEETO_GPU ?= L4,T4
OUT ?= /tmp/speeto-e2e

help:
	@echo "Speeto — lệnh Make cho Linux"
	@echo ""
	@echo "  make deps          Cài thư viện hệ thống Ubuntu/Debian (GTK3, GStreamer, FFmpeg)"
	@echo "  make doctor        Kiểm tra các thư viện và công cụ trên máy"
	@echo "  make run           Chạy ứng dụng desktop (tự dùng Google Colab CLI nếu có)"
	@echo "  make run-colab     Chạy ứng dụng desktop ở chế độ Google Colab GPU thật (có log)"
	@echo "  make run-mock      Chạy ứng dụng desktop ở chế độ mô phỏng (0 CU)"
	@echo "  make release          Build bản release (target/release/speeto)"
	@echo "  make run-release      Build và chạy bản release"
	@echo "  make build-cli        Build CLI thuần core (target/debug/speeto-cli)"
	@echo "  make release-cli      Build CLI release thuần core (target/release/speeto-cli)"
	@echo "  make package-deb      Đóng gói Linux .deb vào dist/"
	@echo "  make package-appimage Tạo AppDir / AppImage Linux vào dist/"
	@echo "  make check         Chạy fmt + clippy + test toàn bộ workspace"
	@echo "  make check-core    Chạy fmt + clippy + test riêng localizer-core (không cần GStreamer)"
	@echo "  make test-ignored  Chạy integration test với FFmpeg & GStreamer thật"
	@echo "  make e2e MEDIA=<file> [OUT=/tmp/out] [TITLE='...']"
	@echo "                     Chạy bản địa hóa E2E trực tiếp bằng CLI trên Colab GPU"
	@echo "  make clean         Xóa thư mục build target/"

deps:
	sudo apt-get update
	sudo apt-get install -y \
		pkg-config \
		libgtk-3-dev \
		libgstreamer1.0-dev \
		libgstreamer-plugins-base1.0-dev \
		gstreamer1.0-plugins-good \
		gstreamer1.0-libav \
		ffmpeg

doctor:
	@echo "=== Kiểm tra môi trường Linux cho Speeto ==="
	@for pkg in gtk+-3.0 gstreamer-1.0 gstreamer-video-1.0 gstreamer-app-1.0; do \
		printf "  %-24s " "$$pkg"; \
		if pkg-config --exists "$$pkg" 2>/dev/null; then \
			echo "OK ($$(pkg-config --modversion "$$pkg"))"; \
		else \
			echo "THIẾU (chạy: make deps)"; \
		fi; \
	done
	@for bin in cargo ffmpeg ffprobe colab yt-dlp rclone; do \
		printf "  %-24s " "$$bin"; \
		if command -v "$$bin" >/dev/null 2>&1; then \
			echo "OK ($$(command -v "$$bin"))"; \
		elif [ -x "$$HOME/.local/bin/$$bin" ]; then \
			echo "OK ($$HOME/.local/bin/$$bin)"; \
		else \
			echo "THIẾU"; \
		fi; \
	done

_check-desktop-deps:
	@if ! pkg-config --exists gstreamer-1.0 gstreamer-video-1.0 gstreamer-app-1.0 gtk+-3.0 2>/dev/null; then \
		echo "Lỗi: Thiếu thư viện GTK3 hoặc GStreamer dev. Hãy chạy 'make deps' trước."; \
		exit 1; \
	fi

run: _check-desktop-deps
	$(CARGO) run --locked -p speeto

run-colab: _check-desktop-deps
	SPEETO_PROVIDER=colab SPEETO_COLAB_VERBOSE=1 SPEETO_COLAB_GPU=$(SPEETO_GPU) \
		$(CARGO) run --locked -p speeto

run-mock: _check-desktop-deps
	SPEETO_PROVIDER=mock $(CARGO) run --locked -p speeto

build: _check-desktop-deps
	$(CARGO) build --locked -p speeto

release: _check-desktop-deps
	$(CARGO) build --locked --release -p speeto

run-release: _check-desktop-deps
	$(CARGO) run --locked --release -p speeto

build-cli:
	$(CARGO) build --locked -p localizer-core --bin speeto-cli

release-cli:
	$(CARGO) build --locked --release -p localizer-core --bin speeto-cli

package-deb: release
	./packaging/linux/build-deb.sh --skip-build

package-appimage: release
	./packaging/linux/build-appimage.sh --skip-build

check: _check-desktop-deps
	$(CARGO) fmt --all -- --check
	$(CARGO) clippy --locked --workspace --all-targets -- -D warnings
	$(CARGO) test --locked --workspace

check-core:
	$(CARGO) fmt --all -- --check
	$(CARGO) clippy --locked -p localizer-core --all-targets -- -D warnings
	$(CARGO) test --locked -p localizer-core

test-ignored: _check-desktop-deps
	$(CARGO) test --locked --workspace -- --ignored

e2e:
	@if [ -z "$(MEDIA)" ]; then \
		echo "Cách dùng: make e2e MEDIA=/duong/dan/video.mp4 [OUT=/tmp/speeto-e2e] [TITLE='Tên bài giảng']"; \
		exit 1; \
	fi
	SPEETO_COLAB_VERBOSE=1 SPEETO_COLAB_GPU=$(SPEETO_GPU) \
		$(CARGO) run --locked -p localizer-core --example colab_e2e -- "$(MEDIA)" "$(OUT)" $(if $(TITLE),"$(TITLE)",)

clean:
	$(CARGO) clean
