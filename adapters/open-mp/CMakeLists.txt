cmake_minimum_required(VERSION 3.19)
project(crustline-open-mp LANGUAGES CXX VERSION 0.1.0)

# Official open.mp servers are 32-bit, so this is the default. A server that
# was built for 64 bits needs CRUSTLINE_ARCH=x86_64.
set(CRUSTLINE_ARCH "x86" CACHE STRING "Architecture of the open.mp server: x86 or x86_64")

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS ON)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
# For the old CMake files of the dependencies.
set(CMAKE_POLICY_VERSION_MINIMUM 3.5)
# The owner of a server does not have to install the runtime of Visual C++.
set(CMAKE_POLICY_DEFAULT_CMP0091 NEW)
set(CMAKE_MSVC_RUNTIME_LIBRARY MultiThreaded)

if(NOT CMAKE_BUILD_TYPE AND NOT CMAKE_CONFIGURATION_TYPES)
	set(CMAKE_BUILD_TYPE Release)
endif()

if(UNIX AND CRUSTLINE_ARCH STREQUAL "x86")
	add_compile_options(-m32)
	add_link_options(-m32)
elseif(WIN32 AND CRUSTLINE_ARCH STREQUAL "x86" AND NOT CMAKE_SIZEOF_VOID_P EQUAL 4)
	message(FATAL_ERROR "Choose the 32-bit compiler, for example with -A Win32")
endif()

# The versions that open.mp 1.6.7 uses.
include(FetchContent)
FetchContent_Declare(sdk
	GIT_REPOSITORY https://github.com/openmultiplayer/open.mp-sdk.git
	GIT_TAG 08cc69a32d96c0eb8fe063d26c78259e54ca853f
)
FetchContent_Declare(httplib
	GIT_REPOSITORY https://github.com/openmultiplayer/cpp-httplib.git
	GIT_TAG 12a865dad322c51bdfe3f78e2f5fee0e0ba8cb36
	# Only the header is needed.
	SOURCE_SUBDIR none
)
FetchContent_Declare(pawn
	GIT_REPOSITORY https://github.com/openmultiplayer/compiler.git
	GIT_TAG 5904ab8eac2a24706f303422cf1c307b319f76f0
	SOURCE_SUBDIR none
)
FetchContent_Declare(json
	URL https://github.com/nlohmann/json/releases/download/v3.12.0/json.hpp
	URL_HASH SHA256=aaf127c04cb31c406e5b04a63f1ae89369fccde6d8fa7cdda1ed4f32dfc5de63
	DOWNLOAD_NO_EXTRACT TRUE
	SOURCE_SUBDIR none
)
FetchContent_MakeAvailable(sdk httplib pawn json)

find_package(Threads REQUIRED)

add_library(crustline-node STATIC src/node.cpp)
target_include_directories(crustline-node PUBLIC src)
target_include_directories(crustline-node SYSTEM PRIVATE ${httplib_SOURCE_DIR} ${json_SOURCE_DIR})
target_link_libraries(crustline-node PUBLIC Threads::Threads)
if(WIN32)
	target_link_libraries(crustline-node PUBLIC ws2_32)
endif()

add_library(crustline MODULE src/component.cpp)
target_include_directories(crustline SYSTEM PRIVATE
	${pawn_SOURCE_DIR}/source ${pawn_SOURCE_DIR}/source/linux)
# Without it, the header of Pawn defines the types of <stdint.h> itself.
target_compile_definitions(crustline PRIVATE HAVE_STDINT_H=1)
target_link_libraries(crustline PRIVATE crustline-node OMP-SDK)
# Without the warnings of the headers.
foreach(library OMP-SDK glm::glm robin_hood span-lite string-view-lite)
	target_include_directories(crustline SYSTEM PRIVATE
		$<TARGET_PROPERTY:${library},INTERFACE_INCLUDE_DIRECTORIES>)
endforeach()
# open.mp loads every library in its directory `components`.
set_target_properties(crustline PROPERTIES PREFIX "" CXX_VISIBILITY_PRESET hidden)

foreach(target crustline-node crustline)
	if(MSVC)
		target_compile_options(${target} PRIVATE /W4 /utf-8)
	else()
		target_compile_options(${target} PRIVATE -Wall -Wextra)
	endif()
endforeach()
if(NOT MSVC)
	# PROVIDE_UID of the SDK defines a constant that is not always used.
	target_compile_options(crustline PRIVATE -Wno-unused-const-variable)
endif()
if(UNIX)
	# The server may run on a system with an older C++ library.
	target_link_options(crustline PRIVATE -static-libstdc++ -static-libgcc -Wl,--no-undefined)
endif()
