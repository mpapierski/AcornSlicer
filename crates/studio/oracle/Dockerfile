# Compiler and libraries for the build on Linux. See README.md.
FROM ubuntu:24.04
ENV CC=clang CXX=clang++
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl gnupg \
    && curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key | gpg --dearmor -o /usr/share/keyrings/llvm.gpg \
    && echo "deb [signed-by=/usr/share/keyrings/llvm.gpg] https://apt.llvm.org/noble/ llvm-toolchain-noble-21 main" \
        > /etc/apt/sources.list.d/llvm.list \
    && apt-get update && apt-get install -y --no-install-recommends \
        clang-21 lld-21 libc++-21-dev libc++abi-21-dev cmake ninja-build make rsync python3 patch unzip bzip2 \
        libgmp-dev libssl-dev libpng-dev libexpat1-dev zlib1g-dev \
    && ln -s clang-21 /usr/bin/clang && ln -s clang++-21 /usr/bin/clang++ && ln -s ld.lld-21 /usr/bin/ld.lld
