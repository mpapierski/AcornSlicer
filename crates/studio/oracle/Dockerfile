# Compiler and libraries for the build on Linux. See README.md. The system, the compiler and libc++
# are pinned, since they could change what Studio computes.
FROM ubuntu:24.04@sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09
ENV CC=clang CXX=clang++
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl gnupg \
    && curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key | gpg --dearmor -o /usr/share/keyrings/llvm.gpg \
    && echo "deb [signed-by=/usr/share/keyrings/llvm.gpg] https://apt.llvm.org/noble/ llvm-toolchain-noble-21 main" \
        > /etc/apt/sources.list.d/llvm.list \
    && llvm='1:21.1.8~++20251221032922+2078da43e25a-1~exp1~20251221153059.70' \
    && apt-get update && apt-get install -y --no-install-recommends \
        "clang-21=$llvm" "lld-21=$llvm" "libc++-21-dev=$llvm" "libc++abi-21-dev=$llvm" cmake ninja-build make rsync python3 patch unzip bzip2 \
        libgmp-dev libssl-dev libpng-dev libexpat1-dev zlib1g-dev \
    && ln -s clang-21 /usr/bin/clang && ln -s clang++-21 /usr/bin/clang++ && ln -s ld.lld-21 /usr/bin/ld.lld
