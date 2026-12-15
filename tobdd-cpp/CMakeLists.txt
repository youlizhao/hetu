cmake_minimum_required(VERSION 3.10)
project(tobdd_encoder CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
if(NOT CMAKE_BUILD_TYPE)
  set(CMAKE_BUILD_TYPE Release CACHE STRING "" FORCE)
endif()

find_package(Threads REQUIRED)

# TOBDD and nlohmann/json are fetched into vendor/ by scripts/setup_tobdd.sh.
set(VENDOR ${CMAKE_CURRENT_SOURCE_DIR}/../vendor)
set(TOBDD_DIR ${VENDOR}/tobdd)
if(NOT EXISTS ${TOBDD_DIR}/src/Nanobdd.cpp OR NOT EXISTS ${VENDOR}/nlohmann/json.hpp)
  message(FATAL_ERROR "TOBDD sources not found: run scripts/setup_tobdd.sh first")
endif()

# The lock-free part of TOBDD (the TBB-based Cache.cpp is not used).
add_library(nanobdd STATIC
  ${TOBDD_DIR}/src/Nanobdd.cpp
  ${TOBDD_DIR}/src/Bdd.cpp
  ${TOBDD_DIR}/src/NodeTable.cpp
)
target_include_directories(nanobdd
  PRIVATE ${TOBDD_DIR}/src
  PUBLIC ${TOBDD_DIR}/include ${TOBDD_DIR}/include/nanobdd
)
target_link_libraries(nanobdd PUBLIC Threads::Threads)

add_executable(tobdd-encoder src/main.cpp)
target_include_directories(tobdd-encoder PRIVATE ${VENDOR})
target_link_libraries(tobdd-encoder PRIVATE nanobdd)
