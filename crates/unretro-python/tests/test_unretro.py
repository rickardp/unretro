"""
Comprehensive tests for unretro Python bindings.

Tests cover:
- Loader iteration
- Entry IO interface
- open(), walk(), listdir() functions
- Inline test archives (ZIP, TAR, GZIP, BZIP2)
- Real test files from testdata
"""

import io
import os
import struct
import sys
import bz2
import gzip
import tarfile
import tempfile
import zipfile
import warnings
from pathlib import Path

import pytest

import unretro


# =============================================================================
# Test Fixtures - Inline Archives
# =============================================================================

@pytest.fixture
def simple_zip_bytes():
    """Create a simple ZIP archive in memory."""
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, 'w', zipfile.ZIP_DEFLATED) as zf:
        zf.writestr('hello.txt', b'Hello, World!')
        zf.writestr('data.bin', bytes(range(256)))
        zf.writestr('folder/nested.txt', b'Nested file content')
    return buf.getvalue()


@pytest.fixture
def simple_tar_bytes():
    """Create a simple TAR archive in memory."""
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode='w') as tf:
        # Add a text file
        data = b'TAR file content here'
        info = tarfile.TarInfo(name='readme.txt')
        info.size = len(data)
        tf.addfile(info, io.BytesIO(data))

        # Add binary data
        binary = bytes(range(128))
        info = tarfile.TarInfo(name='binary.dat')
        info.size = len(binary)
        tf.addfile(info, io.BytesIO(binary))
    return buf.getvalue()


@pytest.fixture
def simple_gzip_bytes():
    """Create a GZIP compressed file in memory."""
    original = b'This is the original uncompressed content. ' * 10
    return gzip.compress(original)


@pytest.fixture
def temp_zip_file(simple_zip_bytes, tmp_path):
    """Write ZIP to a temporary file."""
    path = tmp_path / "test.zip"
    path.write_bytes(simple_zip_bytes)
    return str(path)


@pytest.fixture
def temp_tar_file(simple_tar_bytes, tmp_path):
    """Write TAR to a temporary file."""
    path = tmp_path / "test.tar"
    path.write_bytes(simple_tar_bytes)
    return str(path)


@pytest.fixture
def temp_gzip_file(simple_gzip_bytes, tmp_path):
    """Write GZIP to a temporary file."""
    path = tmp_path / "test.txt.gz"
    path.write_bytes(simple_gzip_bytes)
    return str(path)


# Path to real test files (relative to this test file)
# tests/test_unretro.py is at crates/unretro-python/tests/test_unretro.py
# parent chain: tests -> unretro-python -> crates -> repo-root
REPO_ROOT = Path(__file__).parent.parent.parent.parent
# The samples repository: named by UNRETRO_SAMPLES, else a checkout beside this one.
TESTDATA_DIR = Path(
    os.environ.get("UNRETRO_SAMPLES") or REPO_ROOT.parent / "unretro-samples" / "data"
)
UNRETRO_TESTDATA = REPO_ROOT / "testdata"


def has_testdata():
    """Check if test data directory exists."""
    return TESTDATA_DIR.exists() and TESTDATA_DIR.is_dir()


def has_lha_testdata():
    """Check if LHA test file exists."""
    lha_file = TESTDATA_DIR / "test.lha"
    return lha_file.exists() and lha_file.is_file()


# =============================================================================
# Tests: Loader Class
# =============================================================================

class TestLoader:
    """Tests for unretro.Loader class."""

    def test_loader_from_path_zip(self, temp_zip_file):
        """Test loading a ZIP file from path."""
        loader = unretro.Loader(path=temp_zip_file)
        assert repr(loader).startswith("Loader(path=")

    def test_loader_from_bytes_zip(self, simple_zip_bytes):
        """Test loading a ZIP from bytes."""
        loader = unretro.Loader(data=simple_zip_bytes, name="test.zip")
        assert repr(loader).startswith("Loader(data=")

    def test_loader_iteration_zip(self, temp_zip_file):
        """Test iterating over ZIP entries."""
        entries = list(unretro.Loader(path=temp_zip_file))
        assert len(entries) == 3

        names = {e.name for e in entries}
        assert "hello.txt" in names
        assert "data.bin" in names
        assert "nested.txt" in names

    def test_loader_iteration_tar(self, temp_tar_file):
        """Test iterating over TAR entries."""
        entries = list(unretro.Loader(path=temp_tar_file))
        assert len(entries) == 2

        names = {e.name for e in entries}
        assert "readme.txt" in names
        assert "binary.dat" in names

    def test_loader_from_bytes_tar(self, simple_tar_bytes):
        """Test loading TAR from bytes."""
        entries = list(unretro.Loader(data=simple_tar_bytes, name="test.tar"))
        assert len(entries) == 2

    def test_loader_max_depth(self, temp_zip_file):
        """Test max_depth setting."""
        loader = unretro.Loader(path=temp_zip_file).with_max_depth(1)
        entries = list(loader)
        # Should still work with depth 1
        assert len(entries) >= 1

    @pytest.mark.parametrize("from_bytes", [False, True])
    @pytest.mark.parametrize("filtered", [False, True])
    def test_loader_warns_for_skipped_entries(self, tmp_path, from_bytes, filtered):
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", zipfile.ZIP_STORED) as zf:
            zf.writestr("good.txt", b"readable")
            zf.writestr("bad.txt", b"unique damaged payload")
        damaged = buf.getvalue().replace(b"unique damaged payload", b"Unique damaged payload")
        if from_bytes:
            loader = unretro.Loader(data=damaged, name="damaged.zip")
        else:
            path = tmp_path / "damaged.zip"
            path.write_bytes(damaged)
            loader = unretro.Loader(path=str(path))
        if filtered:
            loader = loader.filter_extension(["does-not-match"])
        for _ in range(2):
            with pytest.warns(UserWarning, match="ContainerEntriesSkipped") as seen:
                iterator = iter(loader)
                entries = list(iterator)
                assert list(iterator) == []
            assert len(seen) == 1
            assert [entry.name for entry in entries] == ([] if filtered else ["good.txt"])

    def test_loader_yields_a_nested_container_that_cannot_be_opened(self):
        """Its data is not lost."""
        broken = b"Rar!\x1a\x07\x01\x00" + b"U" * 60
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w") as archive:
            archive.writestr("broken.rar", broken)
        with pytest.warns(UserWarning, match="NestedContainerOpenFailed"):
            loader = unretro.Loader(data=buffer.getvalue(), name="a.zip")
            found = [(entry.path, entry.read()) for entry in loader]
        assert found == [("a.zip/broken.rar", broken)]

    def test_loader_recoverable_warning_can_be_an_error(self):
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", zipfile.ZIP_STORED) as zf:
            zf.writestr("bad.txt", b"unique damaged payload")
        damaged = buf.getvalue().replace(b"unique damaged payload", b"Unique damaged payload")
        with warnings.catch_warnings():
            warnings.simplefilter("error", UserWarning)
            with pytest.raises(UserWarning, match="ContainerEntriesSkipped"):
                list(unretro.Loader(data=damaged, name="damaged.zip"))

    def test_loader_healthy_archive_does_not_warn(self, simple_zip_bytes, recwarn):
        assert len(list(unretro.Loader(data=simple_zip_bytes, name="good.zip"))) == 3
        assert not recwarn

    def test_loader_missing_path_raises(self, tmp_path):
        """Iterating a missing root raises instead of yielding nothing."""
        with pytest.raises(RuntimeError, match="missing.zip"):
            list(unretro.Loader(path=str(tmp_path / "missing.zip")))

    def test_loader_corrupt_root_raises(self, tmp_path):
        """Iterating a corrupt root raises instead of yielding nothing."""
        bad = tmp_path / "bad.zip"
        bad.write_bytes(b"PK\x03\x04garbage")
        with pytest.raises(RuntimeError, match="bad.zip"):
            list(unretro.Loader(path=str(bad)))

    def test_loader_unsupported_root_raises(self, tmp_path):
        """Iterating a non-container root raises instead of yielding nothing."""
        plain = tmp_path / "plain.txt"
        plain.write_text("hello")
        with pytest.raises(RuntimeError, match="plain.txt"):
            list(unretro.Loader(path=str(plain)))

    def test_loader_corrupt_bytes_raises(self):
        """Iterating corrupt in-memory data raises instead of yielding nothing."""
        loader = unretro.Loader(data=b"PK\x03\x04garbage", name="bad.zip")
        with pytest.raises(RuntimeError, match="bad.zip"):
            list(loader)

    def test_loader_missing_path_raises_with_filter(self, tmp_path):
        """A filter does not hide a root failure."""
        loader = unretro.Loader(path=str(tmp_path / "missing.zip")).filter_extension(["txt"])
        with pytest.raises(RuntimeError, match="missing.zip"):
            list(loader)

    def test_loader_filter_matching_nothing_does_not_raise(self, temp_zip_file):
        """An empty result from a readable root is not a failure."""
        loader = unretro.Loader(path=temp_zip_file).filter_extension(["no-such-ext"])
        assert list(loader) == []

    def test_loader_root_failure_raises_on_each_iteration(self, tmp_path):
        """A Loader is re-iterable; the failure is reported every time."""
        loader = unretro.Loader(path=str(tmp_path / "missing.zip"))
        for _ in range(2):
            with pytest.raises(RuntimeError):
                list(loader)

    def test_loader_filter_extension(self, temp_zip_file):
        """Test extension filtering."""
        loader = unretro.Loader(path=temp_zip_file).filter_extension(["txt"])
        entries = list(loader)

        # Should only get .txt files
        for e in entries:
            assert e.extension == "txt"

    def test_loader_filter_path(self, temp_zip_file):
        """Test path prefix filtering."""
        loader = unretro.Loader(path=temp_zip_file).filter_path("folder")
        entries = list(loader)

        # May or may not have results depending on path structure
        for e in entries:
            assert "folder" in e.path

    def test_loader_requires_path_or_data(self):
        """Test that Loader requires either path or data."""
        with pytest.raises(ValueError, match="Either path or data"):
            unretro.Loader()

    def test_loader_data_requires_name(self, simple_zip_bytes):
        """Test that loading from data requires name."""
        with pytest.raises(ValueError, match="name is required"):
            unretro.Loader(data=simple_zip_bytes)

    def test_loader_cannot_have_both_path_and_data(self, simple_zip_bytes, temp_zip_file):
        """Test that both path and data cannot be specified."""
        with pytest.raises(ValueError, match="Cannot specify both"):
            unretro.Loader(path=temp_zip_file, data=simple_zip_bytes, name="test.zip")


# =============================================================================
# Tests: Entry Class
# =============================================================================

class TestEntry:
    """Tests for unretro.Entry class."""

    def test_entry_properties(self, temp_zip_file):
        """Test entry properties."""
        for entry in unretro.Loader(path=temp_zip_file):
            if entry.name == "hello.txt":
                assert entry.size == 13  # "Hello, World!"
                assert entry.extension == "txt"
                assert "hello.txt" in entry.path
                break

    def test_entry_read_all(self, temp_zip_file):
        """Test reading all data from entry."""
        for entry in unretro.Loader(path=temp_zip_file):
            if entry.name == "hello.txt":
                data = entry.read()
                assert data == b"Hello, World!"
                break

    def test_entry_read_partial(self, temp_zip_file):
        """Test partial reads."""
        for entry in unretro.Loader(path=temp_zip_file):
            if entry.name == "hello.txt":
                chunk1 = entry.read(5)
                chunk2 = entry.read(5)
                chunk3 = entry.read()  # Rest

                assert chunk1 == b"Hello"
                assert chunk2 == b", Wor"
                assert chunk3 == b"ld!"
                break

    def test_entry_seek_tell(self, temp_zip_file):
        """Test seek and tell."""
        for entry in unretro.Loader(path=temp_zip_file):
            if entry.name == "hello.txt":
                assert entry.tell() == 0

                entry.read(5)
                assert entry.tell() == 5

                entry.seek(0)
                assert entry.tell() == 0

                entry.seek(0, 2)  # End
                assert entry.tell() == 13
                break

    def test_entry_seek_whence(self, temp_zip_file):
        """Test seek with different whence values."""
        for entry in unretro.Loader(path=temp_zip_file):
            if entry.name == "hello.txt":
                # SEEK_SET (0)
                entry.seek(5, 0)
                assert entry.tell() == 5

                # SEEK_CUR (1)
                entry.seek(2, 1)
                assert entry.tell() == 7

                # SEEK_END (2)
                entry.seek(-3, 2)
                assert entry.tell() == 10
                break

    def test_entry_len(self, temp_zip_file):
        """Test __len__."""
        for entry in unretro.Loader(path=temp_zip_file):
            if entry.name == "hello.txt":
                assert len(entry) == 13
                break

    def test_entry_io_methods(self, temp_zip_file):
        """Test IO interface methods."""
        for entry in unretro.Loader(path=temp_zip_file):
            assert entry.readable() is True
            assert entry.writable() is False
            assert entry.seekable() is True
            break

    def test_entry_binary_data(self, temp_zip_file):
        """Test reading binary data."""
        for entry in unretro.Loader(path=temp_zip_file):
            if entry.name == "data.bin":
                data = entry.read()
                assert len(data) == 256
                assert data == bytes(range(256))
                break

    def test_entry_repr(self, temp_zip_file):
        """Test entry __repr__."""
        for entry in unretro.Loader(path=temp_zip_file):
            r = repr(entry)
            assert "Entry(" in r
            assert "path=" in r
            assert "size=" in r
            break


# =============================================================================
# Tests: open() Function
# =============================================================================

class TestOpen:
    """Tests for unretro.open() function."""

    def test_open_basic(self, temp_zip_file):
        """Test basic open usage."""
        # Note: open returns the first entry in the archive when given archive path
        with unretro.open(temp_zip_file) as f:
            data = f.read()
            assert len(data) > 0

    def test_open_context_manager(self, temp_zip_file):
        """Test open as context manager."""
        with unretro.open(temp_zip_file) as f:
            assert f.readable()
            data = f.read()
            assert len(data) > 0
        # Entry should be closed after context

    def test_open_explicit_close(self, temp_zip_file):
        """Test explicit close."""
        f = unretro.open(temp_zip_file)
        data = f.read()
        assert len(data) > 0
        f.close()

    def test_open_not_found(self, tmp_path):
        """Test opening non-existent file."""
        with pytest.raises(FileNotFoundError):
            unretro.open(str(tmp_path / "nonexistent.zip"))

    def test_open_missing_entry_in_archive(self, temp_zip_file):
        """Test opening a missing entry inside a readable archive."""
        with pytest.raises(FileNotFoundError):
            unretro.open(temp_zip_file + "/no-such-entry.bin")

    def test_open_corrupt_root_raises_runtime_error(self, tmp_path):
        """A root that exists but cannot be parsed is not reported as missing."""
        bad = tmp_path / "bad.zip"
        bad.write_bytes(b"PK\x03\x04garbage")
        with pytest.raises(RuntimeError, match="bad.zip"):
            unretro.open(str(bad))

    def test_open_empty_archive(self, tmp_path):
        """A readable archive with no entries has nothing to open."""
        zip_path = tmp_path / "empty.zip"
        with zipfile.ZipFile(zip_path, "w"):
            pass
        with pytest.raises(FileNotFoundError):
            unretro.open(str(zip_path))

    @pytest.mark.skipif(
        sys.platform == "win32" or getattr(os, "geteuid", lambda: 1)() == 0,
        reason="needs POSIX permissions and a non-root user",
    )
    def test_open_unreadable_root_raises_os_error(self, temp_zip_file):
        """A root that exists but cannot be read is an OSError, not 'missing'."""
        os.chmod(temp_zip_file, 0)
        try:
            with pytest.raises(OSError) as excinfo:
                unretro.open(temp_zip_file)
            assert not isinstance(excinfo.value, FileNotFoundError)
        finally:
            os.chmod(temp_zip_file, 0o600)

    def test_open_unsupported_root_raises_runtime_error(self, tmp_path):
        """A root that is not a container is not reported as missing."""
        plain = tmp_path / "plain.txt"
        plain.write_text("hello")
        with pytest.raises(RuntimeError, match="plain.txt"):
            unretro.open(str(plain))

    def test_open_max_depth(self, temp_zip_file):
        """Test open with max_depth parameter."""
        with unretro.open(temp_zip_file, max_depth=1) as f:
            data = f.read()
            assert len(data) > 0


# =============================================================================
# Tests: walk() Function
# =============================================================================

class TestWalk:
    @pytest.mark.parametrize("topdown", [True, False])
    def test_walk_completion_warnings_honor_filters(self, tmp_path, topdown):
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", zipfile.ZIP_STORED) as zf:
            zf.writestr("good.txt", b"readable")
            zf.writestr("bad.txt", b"unique damaged payload")
        path = tmp_path / "damaged.zip"
        path.write_bytes(buf.getvalue().replace(b"unique damaged payload", b"Unique damaged payload"))
        with pytest.warns(UserWarning, match="ContainerEntriesSkipped") as seen:
            assert list(unretro.walk(str(path), topdown=topdown))
        assert len(seen) == 1
        with warnings.catch_warnings():
            warnings.simplefilter("error", UserWarning)
            with pytest.raises(UserWarning, match="ContainerEntriesSkipped"):
                list(unretro.walk(str(path), topdown=topdown))

    """Tests for unretro.walk() function."""

    def test_walk_basic(self, temp_zip_file):
        """Test basic walk usage."""
        results = list(unretro.walk(temp_zip_file))
        assert len(results) >= 1

    def test_walk_result_unpacking(self, temp_zip_file):
        """Test that WalkResult can be unpacked."""
        for dirpath, dirnames, filenames in unretro.walk(temp_zip_file):
            assert isinstance(dirpath, str)
            assert isinstance(dirnames, list)
            assert isinstance(filenames, list)

    def test_walk_result_properties(self, temp_zip_file):
        """Test WalkResult properties."""
        for result in unretro.walk(temp_zip_file):
            assert hasattr(result, 'dirpath')
            assert hasattr(result, 'dirnames')
            assert hasattr(result, 'filenames')
            break

    def test_walk_result_indexing(self, temp_zip_file):
        """Test WalkResult indexing."""
        for result in unretro.walk(temp_zip_file):
            assert result[0] == result.dirpath
            assert result[1] == result.dirnames
            assert result[2] == result.filenames
            assert result[-1] == result.filenames  # Negative indexing
            break

    def test_walk_topdown_true(self, temp_zip_file):
        """Test walk with topdown=True (default)."""
        results = list(unretro.walk(temp_zip_file, topdown=True))
        assert len(results) >= 1

    def test_walk_topdown_false(self, temp_zip_file):
        """Test walk with topdown=False."""
        results = list(unretro.walk(temp_zip_file, topdown=False))
        assert len(results) >= 1

    def test_walk_max_depth(self, temp_zip_file):
        """Test walk with max_depth."""
        results = list(unretro.walk(temp_zip_file, max_depth=1))
        assert len(results) >= 1

    def test_walk_invalid_path_raises(self, tmp_path):
        """Test walk on a missing path raises RuntimeError when iterated."""
        iterator = unretro.walk(str(tmp_path / "missing.zip"))
        with pytest.raises(RuntimeError):
            next(iterator)


# =============================================================================
# Tests: listdir() Function
# =============================================================================

class TestListdir:
    """Tests for unretro.listdir() function."""

    def test_listdir_basic(self, temp_zip_file):
        """Test basic listdir usage."""
        entries = unretro.listdir(temp_zip_file)
        assert isinstance(entries, list)
        assert len(entries) >= 1

    def test_listdir_returns_names(self, temp_zip_file):
        """Test that listdir returns names, not full paths."""
        entries = unretro.listdir(temp_zip_file)
        for name in entries:
            assert isinstance(name, str)
            assert "/" not in name or name.count("/") == 0  # Just names

    def test_listdir_errors_like_os_listdir(self, tmp_path, temp_zip_file):
        with pytest.raises(FileNotFoundError):
            unretro.listdir(str(tmp_path / "missing.zip"))
        plain = tmp_path / "plain.txt"
        plain.write_text("not an archive")
        with pytest.raises(RuntimeError):
            unretro.listdir(str(plain))

    def test_listdir_of_a_damaged_nested_archive(self, tmp_path):
        inner = _zip_tree([("f", b"f")])
        # The directory is out of bounds.
        damaged = inner[:-6] + b"\xff\xff\xff\x7f" + inner[-2:]
        path = tmp_path / "a.zip"
        path.write_bytes(_zip_tree([("bad.zip", damaged), ("ok", b"")]))
        assert unretro.listdir(str(path)) == ["bad.zip", "ok"]
        with pytest.warns(UserWarning), pytest.raises(RuntimeError):
            unretro.listdir(f"{path}/bad.zip")


# =============================================================================
# Tests: Empty Folders
# =============================================================================

def _zip_tree(members):
    """ZIP of (name, data) pairs; a name ending in a slash is a folder."""
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as zf:
        for name, data in members:
            zf.writestr(name, data)
    return buf.getvalue()


def _tar_tree(members):
    """TAR of (name, data) pairs; a name ending in a slash is a folder."""
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as tf:
        for name, data in members:
            info = tarfile.TarInfo(name.rstrip("/"))
            if name.endswith("/"):
                info.type = tarfile.DIRTYPE
                tf.addfile(info)
            else:
                info.size = len(data)
                tf.addfile(info, io.BytesIO(data))
    return buf.getvalue()


@pytest.mark.parametrize("ext, build", [("zip", _zip_tree), ("tar", _tar_tree)])
class TestEmptyFolders:
    """Empty ZIP and TAR folders in Loader and open()."""

    @staticmethod
    def _write(tmp_path, ext, data):
        path = tmp_path / f"a.{ext}"
        path.write_bytes(data)
        return str(path)

    def test_loader_and_open_see_files_only(self, tmp_path, ext, build):
        path = self._write(tmp_path, ext, build([("hollow/", b""), ("f.txt", b"f")]))
        assert [entry.path for entry in unretro.Loader(path=path)] == [f"{path}/f.txt"]
        with pytest.raises(FileNotFoundError):
            unretro.open(f"{path}/hollow")


# =============================================================================
# Tests: walk() and listdir() Follow os.walk() and os.listdir()
# =============================================================================

@pytest.mark.parametrize("ext, build", [("zip", _zip_tree), ("tar", _tar_tree)])
class TestWalkLikeOsWalk:
    """walk() on an archive against os.walk() on the same tree on disk."""

    MEMBERS = [
        ("top.txt", b"top"),
        ("docs/readme", b"r"),
        ("docs/deep/er/a", b"a"),
        ("docs/same", b"1"),
        ("other/same", b"2"),
        ("hollow/", b""),
        ("p/q/", b""),
        ("p-old/x", b"x"),
    ]
    INNER = [("in/x.txt", b"x"), ("void/", b""), ("y", b"y")]

    @staticmethod
    def _extract(root, members):
        root.mkdir()
        for name, data in members:
            path = root / name
            if name.endswith("/"):
                path.mkdir(parents=True, exist_ok=True)
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)

    def _trees(self, tmp_path, ext, build):
        """The same tree as an archive and as folders, a nested archive included."""
        archive = tmp_path / f"a.{ext}"
        members = self.MEMBERS + [("docs/in.zip", _zip_tree(self.INNER))]
        archive.write_bytes(build(members))
        folder = tmp_path / "real"
        self._extract(folder, self.MEMBERS)
        self._extract(folder / "docs" / "in.zip", self.INNER)
        return str(archive), str(folder)

    @staticmethod
    def _normal(results, top):
        """Results by path; the order of siblings is arbitrary in os.walk()."""
        return {
            dirpath[len(top):].replace(os.sep, "/"): (sorted(dirs), sorted(files))
            for dirpath, dirs, files in results
        }

    @pytest.mark.parametrize("topdown", [True, False])
    @pytest.mark.parametrize("start", [
        "", "/", "/docs", "/docs/", "/docs/deep", "/docs/in.zip", "/docs/in.zip/void",
        "/hollow", "/p", "/top.txt", "/nope", "/hollow/nope",
    ])
    def test_same_tuples(self, tmp_path, ext, build, start, topdown):
        archive, folder = self._trees(tmp_path, ext, build)
        got = list(unretro.walk(archive + start, topdown=topdown))
        expected = list(os.walk(folder + start, topdown=topdown))
        assert len(got) == len(expected)
        assert self._normal(got, archive) == self._normal(expected, folder)
        for result in got:
            assert type(result).__mro__[1] is tuple
            assert result == (result.dirpath, result.dirnames, result.filenames)

        # Each folder comes after its parent, or before it bottom-up.
        order = [r.dirpath.rstrip("/") for r in got]
        if not topdown:
            order.reverse()
        for index, dirpath in enumerate(order[1:], 1):
            assert dirpath.rsplit("/", 1)[0] in order[:index]
        if got:
            assert (got[0] if topdown else got[-1]).dirpath == archive + start

    @pytest.mark.parametrize("start", [
        "", "/", "/docs", "/docs/", "/docs/deep", "/docs/in.zip", "/docs/in.zip/void",
        "/hollow", "/p", "/top.txt", "/nope", "/hollow/nope",
    ])
    def test_listdir_like_os_listdir(self, tmp_path, ext, build, start):
        def outcome(listdir, path):
            try:
                return sorted(listdir(path))
            except OSError as err:
                return type(err)

        archive, folder = self._trees(tmp_path, ext, build)
        assert outcome(unretro.listdir, archive + start) == outcome(os.listdir, folder + start)

    def test_joined_paths_open(self, tmp_path, ext, build):
        archive, _ = self._trees(tmp_path, ext, build)
        seen = {}
        for dirpath, _, filenames in unretro.walk(archive):
            for name in filenames:
                with unretro.open(os.path.join(dirpath, name)) as entry:
                    seen[entry.path] = entry.read()
        assert seen == {e.path: e.read() for e in unretro.Loader(path=archive)}

    def test_current_directory_names(self, tmp_path, ext, build):
        """`tar cf a.tar .` stores names such as `./docs/readme`."""
        path = tmp_path / f"a.{ext}"
        path.write_bytes(build([
            ("./", b""), ("./top", b"t"), ("./docs/", b""), ("./docs/readme", b"r"),
            ("docs//more", b"m"), ("./hollow/", b""),
        ]))
        results = list(unretro.walk(str(path)))
        assert self._normal(results, str(path)) == {
            "": (["docs", "hollow"], ["top"]),
            "/docs": ([], ["more", "readme"]),
            "/hollow": ([], []),
        }
        for dirpath, _, filenames in results:
            for name in filenames:
                assert unretro.open(f"{dirpath}/{name}").read() == name[:1].encode()

    @pytest.mark.parametrize("walk", [unretro.walk, os.walk])
    def test_dirnames_steer_a_top_down_walk(self, tmp_path, ext, build, walk):
        top = self._trees(tmp_path, ext, build)[walk is os.walk]

        def visited(change, **kwargs):
            paths = []
            for dirpath, dirnames, _ in walk(top, **kwargs):
                paths.append(dirpath[len(top):].replace(os.sep, "/"))
                change(dirnames)
            return paths

        everything = visited(lambda names: None)
        without_docs = [p for p in everything if not p.startswith("/docs")]

        def prune(names):
            names[:] = [name for name in names if name != "docs"]

        assert visited(prune) == without_docs
        assert visited(lambda names: names.clear()) == [""]
        assert visited(lambda names: names.append("nope")) == everything
        assert visited(lambda names: names.sort(reverse=True))[1:3] == ["/p-old", "/p"]
        assert sorted(visited(lambda names: names.clear(), topdown=False)) == sorted(everything)

    def test_empty_archives_and_depth(self, tmp_path, ext, build):
        path = tmp_path / f"a.{ext}"
        path.write_bytes(build([("e.zip", _zip_tree([])), ("n.zip", _zip_tree(self.INNER))]))
        root = (str(path), ["e.zip", "n.zip"], [])
        results = list(unretro.walk(str(path)))
        assert results[:2] == [root, (f"{path}/e.zip", [], [])]
        # Like a folder that cannot be read: named, but without a tuple.
        assert list(unretro.walk(str(path), max_depth=1)) == [root]

    def test_real_directory(self, tmp_path, ext, build):
        archive, folder = self._trees(tmp_path, ext, build)
        walked = self._normal(unretro.walk(str(tmp_path)), str(tmp_path))
        assert walked[""] == ([f"a.{ext}", "real"], [])
        assert walked[f"/a.{ext}"][0] == ["docs", "hollow", "other", "p", "p-old"]
        assert walked["/real/docs/deep"] == (["er"], [])

    def test_name_that_is_both_file_and_folder(self, tmp_path, ext, build):
        path = tmp_path / f"a.{ext}"
        path.write_bytes(build([("a", b"1"), ("a/b", b"2")]))
        assert list(unretro.walk(str(path))) == [
            (str(path), ["a"], ["a"]), (f"{path}/a", [], ["b"]),
        ]
        assert unretro.listdir(str(path)) == ["a"]

    def test_many_folders_in_many_archives(self, tmp_path, ext, build):
        inner = _zip_tree([(f"e{i}/", b"") for i in range(20)])
        members = [(f"n{i}.zip", inner) for i in range(200)]
        members += [(f"top{i}/", b"") for i in range(5000)]
        path = tmp_path / f"a.{ext}"
        path.write_bytes(build(members))
        down = list(unretro.walk(str(path)))
        up = list(unretro.walk(str(path), topdown=False))
        assert len(down) == 1 + 5000 + 200 * 21
        assert sorted(down) == sorted(up)

    def test_starts_when_iterated(self, tmp_path, ext, build):
        path = tmp_path / f"a.{ext}"
        iterator = unretro.walk(str(path))
        path.write_bytes(build([("f", b"f")]))
        assert next(iterator) == (str(path), [], ["f"])
        assert next(iterator, None) is None
        assert next(iterator, None) is None


def test_walk_lists_a_file_with_a_fork_once(tmp_path):
    sidecar = _apple_double([(b"TEXT", 1, b"Main", b"x")])
    path = tmp_path / "a.zip"
    path.write_bytes(_zip_tree([
        ("d/app", b"data"), ("__MACOSX/d/._app", sidecar),
    ]))
    assert list(unretro.walk(str(path))) == [
        (str(path), ["d"], []), (f"{path}/d", [], ["app"]),
    ]
    # The fork is found by walking the file itself.
    assert [r.dirpath[len(f"{path}/d/app"):] for r in unretro.walk(f"{path}/d/app")] == [
        "", "/..namedfork", "/..namedfork/rsrc", "/..namedfork/rsrc/TEXT",
    ]


# =============================================================================
# Tests: detect_format() Function
# =============================================================================

class TestDetectFormat:
    """Tests for unretro.detect_format() function."""

    def test_detect_zip(self, temp_zip_file):
        """Test detecting ZIP format from file content."""
        fmt = unretro.detect_format(temp_zip_file)
        assert fmt is not None
        assert "ZIP" in fmt.name or "Zip" in fmt.name

    def test_detect_tar(self, temp_tar_file):
        """Test detecting TAR format from file content."""
        fmt = unretro.detect_format(temp_tar_file)
        assert fmt is not None
        assert "TAR" in fmt.name or "Tar" in fmt.name

    def test_detect_gzip(self, temp_gzip_file):
        """Test detecting GZIP format from file content."""
        fmt = unretro.detect_format(temp_gzip_file)
        assert fmt is not None
        assert "Gzip" in fmt.name or "GZIP" in fmt.name

    def test_zstd_read_and_edit(self, tmp_path):
        path = tmp_path / "test.txt.zst"
        path.write_bytes(bytes.fromhex("28b52ffd0458390000696e697469616cc82052b3"))
        fmt = unretro.detect_format(str(path))
        assert fmt == unretro.ContainerFormat.Zstd
        assert not fmt.is_multi_file
        tx = unretro.Loader(path=str(path)).edit()
        assert tx.read("test.txt") == b"initial"
        tx.replace("test.txt", b"updated" * 100)
        reopened = unretro.Loader(data=tx.commit_bytes(), name=path.name)
        assert [(e.name, e.read()) for e in reopened] == [("test.txt", b"updated" * 100)]

    def test_detect_bzip2(self, tmp_path):
        """Test detecting BZIP2 format from file content."""
        path = tmp_path / "test.txt.bz2"
        path.write_bytes(bz2.compress(b"Hello from bzip2!"))
        fmt = unretro.detect_format(str(path))
        assert fmt == unretro.ContainerFormat.Bzip2
        assert fmt.name == "Bzip2 Compressed"
        assert not fmt.is_multi_file

    def test_bzip2_entry(self):
        """A .bz2 file yields its decompressed payload as one entry."""
        data = bz2.compress(b"Hello from bzip2!")
        entries = [
            (entry.name, entry.read())
            for entry in unretro.Loader(data=data, name="test.txt.bz2")
        ]
        assert entries == [("test.txt", b"Hello from bzip2!")]

    def test_detect_scumm_speech(self, tmp_path):
        """MONSTER.SOU speech bundles map to their own format, not Unknown."""
        voc = b"Creative Voice File\x1a" + (26).to_bytes(2, "little") + b"\x0a\x01\x29\x11"
        voc += b"\x01\x01\x00\x00" + b"x" + b"\x00"
        sou = b"SOU \x00\x00\x00\x00" + b"VCTL" + (8).to_bytes(4, "big") + voc
        path = tmp_path / "MONSTER.SOU"
        path.write_bytes(sou)
        assert unretro.detect_format(str(path)) == unretro.ContainerFormat.ScummSpeech
        assert [e.path for e in unretro.Loader(path=str(path))] == [
            f"{path}/speech_0000.voc"
        ]

    def test_detect_unknown(self, tmp_path):
        """Test detecting unknown format from file content."""
        unknown = tmp_path / "file.unknown"
        unknown.write_bytes(b"not a known container")
        fmt = unretro.detect_format(str(unknown))
        assert fmt is None

    def test_detect_nonexistent_path(self, tmp_path):
        """Test detecting a missing file path."""
        fmt = unretro.detect_format(str(tmp_path / "missing.zip"))
        assert fmt is None


# =============================================================================
# Tests: ContainerFormat Class
# =============================================================================

class TestContainerFormat:
    """Tests for unretro.ContainerFormat class."""

    def test_format_properties(self, temp_zip_file):
        """Test ContainerFormat properties."""
        fmt = unretro.detect_format(temp_zip_file)
        assert fmt is not None
        assert isinstance(fmt.name, str)
        assert isinstance(fmt.is_multi_file, bool)
        assert fmt.is_multi_file is True  # ZIP can hold multiple files


# =============================================================================
# Tests: Resource naming (with_numeric_identifiers)
# =============================================================================

def _resource_fork(resources):
    """Minimal valid resource fork holding `resources`: a list of
    (type, id, name_or_None, data), names in the name list."""
    import struct
    data = b""
    names = b""
    by_type = {}
    for rtype, rid, name, payload in resources:
        by_type.setdefault(rtype, []).append((rid, name, len(data)))
        data += struct.pack(">I", len(payload)) + payload
    type_list = struct.pack(">H", len(by_type) - 1)
    refs = b""
    ref_base = 2 + 8 * len(by_type)
    for rtype, items in by_type.items():
        type_list += struct.pack(">4sHH", rtype, len(items) - 1, ref_base + len(refs))
        for rid, name, off in items:
            if name is None:
                noff = -1
            else:
                noff = len(names)
                names += bytes([len(name)]) + name
            refs += struct.pack(">hhIi", rid, noff, off & 0xFFFFFF, 0)
    tl = type_list + refs
    rmap = b"\0" * 24 + struct.pack(">HH", 28, 28 + len(tl)) + tl + names
    fork = struct.pack(">IIII", 256, 256 + len(data), len(data), len(rmap))
    return fork + b"\0" * 240 + data + rmap


def _macbinary_with_resources(resources):
    """MacBinary file whose resource fork holds `resources` (see _resource_fork)."""
    import struct
    fork = _resource_fork(resources)
    header = bytearray(128)
    header[1] = 4
    header[2:6] = b"Test"
    header[65:73] = b"APPLtest"
    struct.pack_into(">II", header, 83, 0, len(fork))
    return bytes(header) + fork + b"\0" * (-len(fork) % 128)


class TestNumericIdentifiers:
    """Resources are named TYPE/name when named, TYPE/#id otherwise; with
    with_numeric_identifiers() every resource is TYPE/#id (CLI --numeric)."""

    RESOURCES = [(b"CODE", 1, b"Main", b"\x4e\x75"), (b"CODE", 2, None, b"\x4e\x71")]

    def _resource_paths(self, loader):
        return sorted(e.path.split("/..namedfork/rsrc/")[1] for e in loader if "/..namedfork/rsrc/" in e.path)

    def test_default_uses_names(self):
        data = _macbinary_with_resources(self.RESOURCES)
        paths = self._resource_paths(unretro.Loader(data=data, name="app.bin"))
        assert paths == ["CODE/#2", "CODE/Main"]

    def test_numeric_identifiers(self):
        data = _macbinary_with_resources(self.RESOURCES)
        loader = unretro.Loader(data=data, name="app.bin").with_numeric_identifiers()
        assert self._resource_paths(loader) == ["CODE/#1", "CODE/#2"]

    def test_numeric_identifiers_can_be_turned_off(self):
        data = _macbinary_with_resources(self.RESOURCES)
        loader = unretro.Loader(data=data, name="app.bin").with_numeric_identifiers().with_numeric_identifiers(False)
        assert self._resource_paths(loader) == ["CODE/#2", "CODE/Main"]

    def test_resource_data_is_unchanged(self):
        data = _macbinary_with_resources(self.RESOURCES)
        got = {e.path.split("/..namedfork/rsrc/")[1]: e.read()
               for e in unretro.Loader(data=data, name="app.bin").with_numeric_identifiers()
               if "/..namedfork/rsrc/" in e.path}
        assert got == {"CODE/#1": b"\x4e\x75", "CODE/#2": b"\x4e\x71"}


# =============================================================================
# Tests: AppleDouble sidecars, standalone AppleDouble, bare resource forks
# =============================================================================

def _apple_double(resources, type_creator=b"APPLtest", version=0x00020000):
    """AppleDouble file: Finder Info (type/creator) + resource fork entry."""
    import struct
    fork = _resource_fork(resources)
    finder = type_creator + b"\0" * 24
    first = 26 + 2 * 12
    out = struct.pack(">II16sH", 0x00051607, version, b"", 2)
    out += struct.pack(">III", 9, first, len(finder))
    out += struct.pack(">III", 2, first + len(finder), len(fork))
    return out + finder + fork


class TestAppleDoubleAndResourceForks:
    """Resources always appear as `<owner>/..namedfork/rsrc/<TYPE>/#<id>`."""

    RESOURCES = [(b"CODE", 1, b"Main", b"\x4e\x75"), (b"CODE", 2, None, b"\x4e\x71")]

    @staticmethod
    def _leaves(root):
        """{relative path: (data, type_code, creator_code)}; data is read during
        iteration because entries are only valid until the iterator advances."""
        loader = unretro.Loader(path=str(root)).with_numeric_identifiers()
        prefix = str(root) + "/"
        out = {}
        for e in loader:
            rel = e.path[len(prefix):] if e.path.startswith(prefix) else e.path
            meta = e.metadata
            out[rel] = (e.read(), meta and meta.type_code, meta and meta.creator_code)
        return out

    def test_directory_pairs_sidecars(self, tmp_path):
        ad = _apple_double(self.RESOURCES)
        (tmp_path / "app").write_bytes(b"data fork")
        (tmp_path / "._app").write_bytes(ad)
        (tmp_path / "sub").mkdir()
        (tmp_path / "sub" / "tool").write_bytes(b"tool")
        (tmp_path / "sub" / "._tool").write_bytes(ad)
        (tmp_path / "__MACOSX").mkdir()
        (tmp_path / "zipped").write_bytes(b"zipped")
        (tmp_path / "__MACOSX" / "._zipped").write_bytes(ad)

        leaves = self._leaves(tmp_path)
        expected = set()
        for owner in ("app", "sub/tool", "zipped"):
            expected |= {owner, f"{owner}/..namedfork/rsrc/CODE/#1", f"{owner}/..namedfork/rsrc/CODE/#2"}
        assert set(leaves) == expected
        assert leaves["app"] == (b"data fork", "APPL", "test")
        assert leaves["sub/tool"] == (b"tool", "APPL", "test")
        assert leaves["app/..namedfork/rsrc/CODE/#1"][0] == b"\x4e\x75"

    @pytest.mark.skipif(sys.platform != "darwin", reason="native resource forks are macOS-only")
    def test_native_fork_on_non_container_file_is_not_a_root_failure(self, tmp_path):
        """The data fork is not a container, but the file still yields its fork."""
        app = tmp_path / "app"
        app.write_bytes(b"data fork")
        fork = _resource_fork(self.RESOURCES)
        try:
            (app / "..namedfork" / "rsrc").write_bytes(fork)
        except OSError:
            pytest.skip("filesystem without native resource forks")

        # A single-file root yields the raw fork, then its resources.
        loader = unretro.Loader(path=str(app)).with_numeric_identifiers()
        got = {e.path[len(str(app)):]: e.read() for e in loader}
        assert got == {
            "/..namedfork/rsrc": fork,
            "/..namedfork/rsrc/CODE/#1": b"\x4e\x75",
            "/..namedfork/rsrc/CODE/#2": b"\x4e\x71",
        }

        with unretro.open(str(app)) as entry:
            assert entry.path == str(app) + "/..namedfork/rsrc"
            assert entry.read() == fork

    def test_native_fork_on_non_container_file_walk_and_listdir(self, tmp_path):
        """walk and listdir apply the same root-failure rule as Loader and open."""
        app = tmp_path / "app"
        app.write_bytes(b"data fork")
        try:
            (app / "..namedfork" / "rsrc").write_bytes(_resource_fork(self.RESOURCES))
        except OSError:
            pytest.skip("filesystem without native resource forks")

        walked = {r.dirpath[len(str(app)):]: r.filenames for r in unretro.walk(str(app))}
        types = {path: files for path, files in walked.items() if files}
        assert sorted(name for files in types.values() for name in files) == ["#2", "Main"]
        assert all(path.startswith("/..namedfork/rsrc/") for path in types)
        assert unretro.listdir(str(app)) == ["..namedfork"]

    def test_standalone_apple_double(self, tmp_path):
        path = tmp_path / "app.rsrc"
        path.write_bytes(_apple_double(self.RESOURCES))
        assert unretro.detect_format(str(path)) == unretro.ContainerFormat.AppleDouble

        loader = unretro.Loader(path=str(path)).with_numeric_identifiers()
        got = {e.path: e.read() for e in loader}
        rsrc = f"{path}/..namedfork/rsrc"
        assert got == {f"{rsrc}/CODE/#1": b"\x4e\x75", f"{rsrc}/CODE/#2": b"\x4e\x71"}

    @pytest.mark.parametrize("version", [0x00010000, 0x00020000])
    def test_apple_double_is_not_macbinary(self, tmp_path, version):
        path = tmp_path / "app.bin"
        path.write_bytes(_apple_double(self.RESOURCES, version=version))
        assert unretro.detect_format(str(path)) == unretro.ContainerFormat.AppleDouble
        assert not any(e.path.endswith("/_____") for e in unretro.Loader(path=str(path)))

    def test_bare_resource_fork(self, tmp_path):
        path = tmp_path / "app.rsrc"
        path.write_bytes(_resource_fork(self.RESOURCES))
        assert unretro.detect_format(str(path)) == unretro.ContainerFormat.ResourceFork

        loader = unretro.Loader(path=str(path)).with_numeric_identifiers()
        got = {e.path: e.read() for e in loader}
        rsrc = f"{path}/..namedfork/rsrc"
        assert got == {f"{rsrc}/CODE/#1": b"\x4e\x75", f"{rsrc}/CODE/#2": b"\x4e\x71"}

    def test_bare_resource_fork_in_directory(self, tmp_path):
        (tmp_path / "app.rsrc").write_bytes(_resource_fork(self.RESOURCES))
        assert set(self._leaves(tmp_path)) == {
            "app.rsrc/..namedfork/rsrc/CODE/#1",
            "app.rsrc/..namedfork/rsrc/CODE/#2",
        }

    def test_random_bytes_are_not_a_resource_fork(self, tmp_path):
        import random
        rng = random.Random(1234)
        for size in (16, 300, 4096):
            path = tmp_path / f"noise{size}"
            path.write_bytes(bytes(rng.getrandbits(8) for _ in range(size)))
            assert unretro.detect_format(str(path)) is None

    def test_truncated_resource_fork_is_not_detected(self, tmp_path):
        fork = _resource_fork(self.RESOURCES)
        path = tmp_path / "cut.rsrc"
        path.write_bytes(fork[:-1])
        assert unretro.detect_format(str(path)) is None

    def test_macbinary_is_not_a_resource_fork(self, tmp_path):
        path = tmp_path / "app.dat"
        path.write_bytes(_macbinary_with_resources(self.RESOURCES))
        assert unretro.detect_format(str(path)) == unretro.ContainerFormat.MacBinary


def test_audio_tracks_are_tagged_wave_files(tmp_path):
    (tmp_path / "cd.bin").write_bytes(b"\x01" * 2 * 2352)
    sheet = tmp_path / "cd.cue"
    sheet.write_text(
        'PERFORMER "Band"\nTITLE "Album"\nFILE "cd.bin" BINARY\n'
        "TRACK 01 AUDIO\nTITLE One\nINDEX 01 00:00:00\n"
        "TRACK 02 AUDIO\nINDEX 01 00:00:01\n"
    )
    entries = [(entry, entry.read()) for entry in unretro.Loader(path=str(sheet))]
    (first, data), (second, _) = entries
    assert first.path.endswith("track01 - One.wav")
    assert second.path.endswith("track02.wav")
    assert data[:4] == b"RIFF"
    assert data[44 : 44 + 2352] == b"\x01" * 2352
    tags = first.metadata.audio
    assert isinstance(tags, unretro.AudioTags)
    assert (tags.track_number, tags.title, tags.performer) == (1, "One", None)
    assert (tags.album, tags.album_performer) == ("Album", "Band")
    assert not first.metadata.is_empty()


# =============================================================================
# Tests: Real Test Files (when available)
# =============================================================================

@pytest.mark.skipif(not has_testdata(), reason="Test data not available")
def test_beos_attributes():
    image = UNRETRO_TESTDATA / "bfs" / "tiny.img.gz"
    metadata = {
        entry.path.rsplit("/", 1)[-1]: entry.metadata
        for entry in unretro.Loader(path=str(image))
    }
    [attribute] = metadata["typed.txt"].extended_attributes
    assert isinstance(attribute, unretro.ExtendedAttribute)
    assert attribute.name == "BEOS:TYPE"
    assert attribute.type_code == int.from_bytes(b"MIMS", "big")
    assert attribute.value == b"text/plain\0"
    assert repr(attribute) == 'ExtendedAttribute("BEOS:TYPE", MIMS, 11 bytes)'
    assert metadata["data.bin"].extended_attributes == []


@pytest.mark.skipif(not has_testdata(), reason="Test data not available")
class TestRealFiles:
    """Tests using real test files from testdata directory."""

    @pytest.mark.skipif(not has_lha_testdata(), reason="LHA test file not available")
    def test_lha_file(self):
        """Test loading LHA archive."""
        lha_path = str(TESTDATA_DIR / "test.lha")
        count = 0
        for entry in unretro.Loader(path=lha_path):
            # Read data within the loop (data only valid during current iteration)
            data = entry.read()
            assert len(data) == entry.size
            count += 1
        assert count >= 1

    @pytest.mark.skipif(not (TESTDATA_DIR / "DEADLOCK.XM.gz").exists(),
                        reason="GZIP test file not available")
    def test_gzip_file(self):
        """Test loading GZIP file."""
        gz_path = str(TESTDATA_DIR / "DEADLOCK.XM.gz")
        with unretro.open(gz_path) as f:
            data = f.read()
            assert len(data) > 0

    @pytest.mark.skipif(not (TESTDATA_DIR / "DOOM.WAD").exists(),
                        reason="WAD test file not available")
    def test_wad_file(self):
        """Test loading WAD game file."""
        wad_path = str(TESTDATA_DIR / "DOOM.WAD")
        entries = list(unretro.Loader(path=wad_path))
        assert len(entries) > 0


# =============================================================================
# Tests: Edge Cases and Error Handling
# =============================================================================

class TestEdgeCases:
    """Tests for edge cases and error handling."""

    def test_empty_archive(self, tmp_path):
        """Test handling of empty archive."""
        # Create empty ZIP
        zip_path = tmp_path / "empty.zip"
        with zipfile.ZipFile(zip_path, 'w') as zf:
            pass  # Empty archive

        entries = list(unretro.Loader(path=str(zip_path)))
        assert len(entries) == 0

    def test_large_file_in_archive(self, tmp_path):
        """Test handling of larger files."""
        # Create ZIP with larger file
        zip_path = tmp_path / "large.zip"
        large_data = b"X" * (1024 * 1024)  # 1MB

        with zipfile.ZipFile(zip_path, 'w', zipfile.ZIP_DEFLATED) as zf:
            zf.writestr('large.bin', large_data)

        with unretro.open(str(zip_path)) as f:
            data = f.read()
            assert len(data) == len(large_data)
            assert data == large_data

    def test_unicode_filename(self, tmp_path):
        """Test handling of unicode filenames."""
        zip_path = tmp_path / "unicode.zip"

        with zipfile.ZipFile(zip_path, 'w') as zf:
            zf.writestr('cafè_日本語.txt', b'Unicode content')

        entries = list(unretro.Loader(path=str(zip_path)))
        assert len(entries) == 1

    def test_multiple_iterations(self, temp_zip_file):
        """Test that loader can be iterated multiple times."""
        loader = unretro.Loader(path=temp_zip_file)

        entries1 = list(loader)
        entries2 = list(loader)

        assert len(entries1) == len(entries2)

    def test_entry_after_iteration(self, temp_zip_file):
        """Test that entries are invalid after iterator advances."""
        entries = []
        for entry in unretro.Loader(path=temp_zip_file):
            entries.append(entry)

        # Entries should NOT be readable after the loop (data is released)
        for entry in entries:
            with pytest.raises(RuntimeError, match="no longer available"):
                entry.read()


# =============================================================================
# Tests: Version and Module
# =============================================================================

class TestModule:
    """Tests for module-level attributes."""

    def test_version(self):
        """Test __version__ attribute."""
        assert hasattr(unretro, '__version__')
        assert isinstance(unretro.__version__, str)
        assert len(unretro.__version__) > 0

    def test_all_exports(self):
        """Test that __all__ exports are accessible."""
        for name in unretro.__all__:
            assert hasattr(unretro, name), f"Missing export: {name}"


if __name__ == "__main__":
    pytest.main([__file__, "-v"])


def test_nested_archive_transaction(simple_zip_bytes):
    outer = io.BytesIO()
    with zipfile.ZipFile(outer, "w", zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("middle.zip.gz", gzip.compress(simple_zip_bytes))
        zf.writestr("root.txt", b"root")

    tx = unretro.Loader(data=outer.getvalue(), name="outer.zip").edit()
    assert isinstance(tx, unretro.EditTransaction)
    inner = tx.container("middle.zip.gz").container("middle.zip")
    assert isinstance(inner, unretro.EditContainer)
    assert inner.read("folder/nested.txt") == b"Nested file content"
    inner.delete("hello.txt")
    inner.replace("folder/nested.txt", b"changed")
    inner.add("folder/added.txt", b"added")
    tx.replace("root.txt", b"updated")
    assert tx.container("middle.zip.gz").container("middle.zip").read("folder/added.txt") == b"added"
    assert tx.read("root.txt") == b"updated"

    result = tx.commit_bytes()
    with zipfile.ZipFile(io.BytesIO(result)) as zf:
        assert zf.read("root.txt") == b"updated"
        with zipfile.ZipFile(io.BytesIO(gzip.decompress(zf.read("middle.zip.gz")))) as child:
            assert set(child.namelist()) == {"data.bin", "folder/nested.txt", "folder/added.txt"}
            assert child.read("data.bin") == bytes(range(256))
            assert child.read("folder/nested.txt") == b"changed"
            assert child.read("folder/added.txt") == b"added"

    with pytest.raises(RuntimeError, match="consumed"):
        inner.read("data.bin")
    with pytest.raises(RuntimeError, match="consumed"):
        tx.commit_bytes()


def test_failed_publication_retains_staged_python_edits(simple_zip_bytes):
    tx = unretro.Loader(data=simple_zip_bytes, name="a.zip").edit()
    tx.replace("data.bin", b"edited")
    with pytest.raises(RuntimeError):
        tx.commit()
    with zipfile.ZipFile(io.BytesIO(tx.commit_bytes())) as zf:
        assert zf.read("data.bin") == b"edited"


def test_byte_commit_keeps_path_source_intact(tmp_path, simple_zip_bytes):
    path = tmp_path / "archive.zip"
    path.write_bytes(simple_zip_bytes)
    tx = unretro.Loader(path=str(path)).edit()
    tx.replace("hello.txt", b"path replacement")
    with zipfile.ZipFile(io.BytesIO(tx.commit_bytes())) as zf:
        assert zf.read("hello.txt") == b"path replacement"
    assert path.read_bytes() == simple_zip_bytes


def test_edit_limits_all_fields(simple_zip_bytes):
    fields = ("max_input_bytes", "max_retained_bytes", "max_members",
              "max_name_bytes", "max_output_bytes")
    defaults = unretro.EditLimits()
    limits = unretro.EditLimits(**{field: 0 for field in fields})
    for field in fields:
        assert getattr(defaults, field) > 0
        assert getattr(limits, field) == 0
        for invalid in (-1, 1 << 65):
            with pytest.raises(OverflowError):
                unretro.EditLimits(**{field: invalid})
    loader = unretro.Loader(data=simple_zip_bytes, name="outer.zip")
    with pytest.raises(unretro.EditError) as caught:
        loader.edit(limits)
    assert isinstance(caught.value, RuntimeError)
    assert caught.value.kind == "resource_limit"
    assert caught.value.path == "outer.zip"
    assert caught.value.containers == []
    assert loader.edit().commit_bytes() == simple_zip_bytes


def test_edit_error_nested_chain_and_limits(simple_zip_bytes):
    source = gzip.compress(simple_zip_bytes)
    loader = unretro.Loader(data=source, name="outer.zip.gz")
    tx = loader.edit(limits=unretro.EditLimits(max_input_bytes=len(source)))
    inner = tx.container("outer.zip")
    with pytest.raises(unretro.EditError) as caught:
        inner.read("missing.txt")
    assert caught.value.kind == "not_found"
    assert caught.value.path == "missing.txt"
    assert caught.value.containers == ["outer.zip.gz", "outer.zip"]

    tx = loader.edit(unretro.EditLimits(max_members=1))
    with pytest.raises(unretro.EditError) as caught:
        tx.container("outer.zip")
    assert caught.value.kind == "resource_limit"
    assert caught.value.path == "outer.zip"
    assert caught.value.containers == ["outer.zip.gz"]


def test_edit_only_prepublication_failures_allow_retry(simple_zip_bytes):
    loader = unretro.Loader(data=gzip.compress(simple_zip_bytes), name="outer.zip.gz")
    tx = loader.edit(unretro.EditLimits(max_output_bytes=0))
    inner = tx.container("outer.zip")
    inner.replace("hello.txt", b"changed")
    with pytest.raises(unretro.EditError) as caught:
        tx.commit()
    assert caught.value.kind == "unsupported_publication"
    assert inner.read("hello.txt") == b"changed"
    with pytest.raises(unretro.EditError) as caught:
        tx.commit_bytes()
    assert caught.value.kind == "resource_limit"
    with pytest.raises(RuntimeError, match="consumed"):
        inner.read("hello.txt")


@pytest.mark.skipif(sys.platform != "linux", reason="directory transactions require Linux")
def test_directory_commit_bytes_keeps_the_transaction(tmp_path):
    source = tmp_path / "set"
    source.mkdir()
    (source / "a").write_bytes(b"old")
    tx = unretro.Loader(path=str(source)).edit()
    tx.replace("a", b"new")
    with pytest.raises(ValueError, match="no single-file byte representation"):
        tx.commit_bytes()
    assert tx.read("a") == b"new"
    tx.commit()
    assert (source / "a").read_bytes() == b"new"


def test_edit_unwrapped_root_errors_keep_their_exception_types(tmp_path):
    with pytest.raises(OSError):
        unretro.Loader(path=str(tmp_path / "missing.zip")).edit()
    with pytest.raises(ValueError):
        unretro.Loader(data=b"plain text", name="notes.txt").edit()


def test_edit_attributes_round_trip(simple_zip_bytes):
    def entries(data):
        return {e.relative_path: e.metadata for e in unretro.Loader(data=data, name="a.zip")}

    tx = unretro.Loader(data=simple_zip_bytes, name="a.zip").edit()
    tx.add("App", b"data", type_code="APPL", creator_code=b"ttxt", finder_flags=0x2000,
           modified=1_000_000_000, modified_is_local=True)
    tx.replace("data.bin", b"new", type_code="0x54455854")
    tx.set_attributes("hello.txt", modified=1_100_000_000, modified_is_local=True, mode=None)
    edited = tx.commit_bytes()
    found = entries(edited)
    app = found["App"]
    assert (app.type_code, app.creator_code, app.finder_flags) == ("APPL", "ttxt", 0x2000)
    assert (app.modified, app.modified_is_local) == (1_000_000_000, True)
    assert found["data.bin"].type_code == "TEXT"
    assert found["hello.txt"].modified == 1_100_000_000
    assert found["hello.txt"].mode.startswith("-rw") and found["hello.txt"].dos_attributes is None

    tx = unretro.Loader(data=simple_zip_bytes, name="a.zip").edit()
    tx.add("SYS", b"", dos_attributes=0x07)
    assert entries(tx.commit_bytes())["SYS"].dos_attributes == 0x07
    with zipfile.ZipFile(io.BytesIO(edited)) as zf:
        assert "__MACOSX/._App" in zf.namelist()

    # What a reader reports can be passed back.
    tx = unretro.Loader(data=simple_zip_bytes, name="a.zip").edit()
    names = ("modified", "modified_is_local", "mode", "type_code", "creator_code", "finder_flags")
    tx.add("Copy", b"data", **{name: getattr(app, name) for name in names})
    copy = entries(tx.commit_bytes())["Copy"]
    assert all(getattr(copy, name) == getattr(app, name) for name in names)


def test_edit_attributes_reject_bad_values(simple_zip_bytes):
    tx = unretro.Loader(data=simple_zip_bytes, name="a.zip").edit()
    with pytest.raises(TypeError, match="colour"):
        tx.add("x", b"", colour=None)
    for bad in ({"type_code": "TOOLONG"}, {"creator_code": b"abc"}, {"mode": "rwx"}):
        with pytest.raises(ValueError):
            tx.add("x", b"", **bad)
    with pytest.raises(unretro.EditError) as error:
        tx.add("x", b"", created=1_000_000_000)
    assert error.value.kind == "unsupported_metadata"
    tx.add("x", b"")


ATTRIBUTES = (
    "modified", "modified_is_local", "created", "created_is_local", "mode",
    "dos_attributes", "type_code", "creator_code", "finder_flags",
)
FORK = "..namedfork/rsrc"


def attributes_of(metadata):
    return {name: getattr(metadata, name) for name in ATTRIBUTES}


def metadata_by_path(data, name):
    loader = unretro.Loader(data=data, name=name)
    return {entry.relative_path: entry.metadata for entry in loader}


def empty_zip():
    buf = io.BytesIO()
    zipfile.ZipFile(buf, "w").close()
    return buf.getvalue()


def resource_fork(payload):
    """A fork with one CODE resource."""
    data = struct.pack(">I", len(payload)) + payload
    header = struct.pack(">4I", 256, 256 + len(data), len(data), 50)
    fork_map = bytes(24) + struct.pack(">HHH4sHHhHII", 28, 50, 0, b"CODE", 0, 10, 1, 0xFFFF, 0, 0)
    return header.ljust(256, b"\0") + data + fork_map


@pytest.mark.parametrize("fixture", ["ddar.dd.hqx", "dda2.dd.hqx"])
def test_edit_diskdoubler_archives(fixture):
    data = (UNRETRO_TESTDATA / "diskdoubler" / fixture).read_bytes()
    owner = {"ddar.dd.hqx": "sources.dd377.ddb.dd", "dda2.dd.hqx": "sources.ddpro11.dd3.dd"}[fixture]
    tx = unretro.Loader(data=data, name=fixture).edit()
    inner = tx.container(owner)
    inner.add("Folder/Notes", b"text", type_code="TEXT", creator_code="ttxt")
    inner.add_directory("Empty")
    data = tx.commit_bytes()
    tx = unretro.Loader(data=data, name=fixture).edit()
    inner = tx.container(owner)
    assert inner.read("folder/notes") == b"text"
    inner.delete("Empty")
    inner.replace("Folder/Notes", b"other")
    assert inner.read("Folder/Notes") == b"other"


@pytest.mark.parametrize("fixture", [
    None,
    "stuffit/classic-m0-text.sit",
    "stuffit/sit5-m0-text.sit",
    "packit/two-members.pit",
    "stuffitx/solid.sitx",
])
def test_edit_resource_forks(fixture):
    archive = (UNRETRO_TESTDATA / fixture).read_bytes() if fixture else empty_zip()
    name = "a" + Path(fixture or "a.zip").suffix
    first, second = resource_fork(b"first"), resource_fork(b"second")

    def edit(archive):
        return unretro.Loader(data=archive, name=name).edit()

    tx = edit(archive)
    tx.add("App", b"data", type_code="APPL", creator_code="ttxt")
    tx.add(f"App/{FORK}", first)
    assert tx.read(f"App/{FORK}") == first
    archive = tx.commit_bytes()
    assert metadata_by_path(archive, name)["App"].type_code == "APPL"

    tx = edit(archive)
    assert tx.read(f"App/{FORK}") == first
    with pytest.raises(unretro.EditError) as error:
        tx.add(f"App/{FORK}", second)
    assert error.value.kind == "already_exists"
    tx.replace(f"App/{FORK}", second)
    assert tx.read(f"App/{FORK}") == second
    archive = tx.commit_bytes()

    tx = edit(archive)
    assert tx.read(f"App/{FORK}") == second
    tx.delete(f"App/{FORK}")
    archive = tx.commit_bytes()

    tx = edit(archive)
    assert tx.read("App") == b"data"
    found = metadata_by_path(archive, name)
    assert found["App"].type_code == "APPL"
    assert not [path for path in found if path.startswith(f"App/{FORK}")]


def test_edit_readme_attribute_example():
    readme = (Path(__file__).parent.parent / "README.md").read_text(encoding="utf-8")
    blocks = [block.split("```")[0] for block in readme.split("```python\n")[1:]]
    example, = [block for block in blocks if FORK in block]
    conversion, = [block for block in blocks if "offset" in block]
    fork = resource_fork(b"code")
    for name, archive in [
        ("a.zip", empty_zip()),
        ("a.sit", (UNRETRO_TESTDATA / "stuffit/classic-m0-text.sit").read_bytes()),
    ]:
        tx = unretro.Loader(data=archive, name=name).edit()
        exec(example, {"tx": tx, "data": b"data", "fork": fork})
        assert tx.read("App") == b"data"
        assert tx.read(f"App/{FORK}") == fork
        app = metadata_by_path(tx.commit_bytes(), name)["App"]
        assert (app.type_code, app.creator_code) == ("APPL", "ttxt")
        assert (app.modified, app.modified_is_local) == (1_000_000_000, True)

    calls = []

    class Recorder:
        def set_attributes(self, path, **attributes):
            calls.append((attributes["modified"], attributes["modified_is_local"]))

    exec(conversion, {"tx": Recorder(), "utc": 10_000, "local": 17_200})
    assert calls == [(17_200, True), (10_000, False)]


@pytest.mark.parametrize("bad", [
    "helloworld", "", "-rw-r--r-", "-rw-r--r--x", "xrw-r--r--", "?rw-r--r--", "-wr-r--r--",
    "-rwtr--r--", "-rwxr-tr--", "-rwxr-xr-s", "-rwxr-xr-S", "-Rw-r--r--", "-rw-r--r-é", "0644",
])
def test_edit_mode_strings_are_strict(bad, simple_tar_bytes):
    tx = unretro.Loader(data=simple_tar_bytes, name="a.tar").edit()
    with pytest.raises(ValueError, match="mode"):
        tx.add("x", b"", mode=bad)
    tx.add("x", b"")


@pytest.mark.parametrize("given, stored", [
    ("-rwxr-xr-x", "-rwxr-xr-x"),
    ("----------", "----------"),
    ("drwx------", "-rwx------"),
    ("-rwsr-sr-t", "-rwxr-xr-x"),
    ("-rwSr-Sr-T", "-rw-r--r--"),
    (0o640, "-rw-r-----"),
    (0, "----------"),
    (0o777, "-rwxrwxrwx"),
])
def test_edit_modes(given, stored, simple_tar_bytes):
    tx = unretro.Loader(data=simple_tar_bytes, name="a.tar").edit()
    tx.add("x", b"", mode=given)
    assert metadata_by_path(tx.commit_bytes(), "a.tar")["x"].mode == stored


@pytest.mark.parametrize("error, attributes", [
    (ValueError, {"mode": -1}),
    (ValueError, {"mode": 0o1000}),
    (ValueError, {"mode": 2**70}),
    (ValueError, {"dos_attributes": -1}),
    (ValueError, {"dos_attributes": 256}),
    (ValueError, {"finder_flags": -1}),
    (ValueError, {"finder_flags": 0x10000}),
    (ValueError, {"modified": 2**63}),
    (ValueError, {"created": -2**63 - 1}),
    (ValueError, {"modified_is_local": True}),
    (ValueError, {"created_is_local": True}),
    (ValueError, {"created_is_local": True, "modified": 1_000_000_000}),
    (ValueError, {"type_code": "é123"}),
    (ValueError, {"creator_code": b"12345"}),
    (TypeError, {"mode": True}),
    (TypeError, {"mode": 1.0}),
    (TypeError, {"mode": b"-rw-r--r--"}),
    (TypeError, {"dos_attributes": True}),
    (TypeError, {"dos_attributes": "1"}),
    (TypeError, {"finder_flags": False}),
    (TypeError, {"modified": 1.5}),
    (TypeError, {"modified": True}),
    (TypeError, {"modified": 1, "modified_is_local": 1}),
    (TypeError, {"type_code": 1}),
    (TypeError, {"creator_code": [1, 2, 3, 4]}),
])
def test_edit_attribute_errors_name_the_keyword(error, attributes, simple_zip_bytes):
    tx = unretro.Loader(data=simple_zip_bytes, name="a.zip").edit()
    keyword = next(iter(attributes))
    for call in (
        lambda: tx.add("x", b"", **attributes),
        lambda: tx.replace("hello.txt", b"", **attributes),
        lambda: tx.set_attributes("hello.txt", **attributes),
    ):
        with pytest.raises(error, match=keyword) as raised:
            call()
        assert type(raised.value) is error
    assert tx.commit_bytes() == simple_zip_bytes


def test_edit_finder_flags_are_kept_by_none_and_cleared_by_zero(simple_zip_bytes):
    def edit(data, **attributes):
        tx = unretro.Loader(data=data, name="a.zip").edit()
        tx.set_attributes("hello.txt", **attributes)
        return tx.commit_bytes()

    def flags(data):
        return metadata_by_path(data, "a.zip")["hello.txt"].finder_flags

    data = edit(simple_zip_bytes, type_code="TEXT", creator_code="ttxt", finder_flags=0x4000)
    assert flags(edit(data, finder_flags=None)) == 0x4000
    assert flags(edit(data, finder_flags=0)) is None


def permissions_tar():
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w", format=tarfile.USTAR_FORMAT) as tf:
        for name, mode in [("tool", 0o755), ("none", 0), ("plain", 0o640)]:
            info = tarfile.TarInfo(name)
            info.mode, info.mtime = mode, 1_000_000_000
            tf.addfile(info)
    return buf.getvalue()


@pytest.mark.parametrize("fixture", [
    "zip",
    "tar",
    "lha/hdr-l0-dos.lha",
    "lha/m-lh5-l1.lha",
    "lha/m-lh5-l2.lha",
    "arj/m1.arj",
    "arc/small.arc",
    "arc/small.pak",
    "zoo/type1.zoo",
    "zoo/type2.zoo",
    "stuffit/classic-m0-both-forks.sit",
    "stuffit/sit5-m0-both-forks.sit",
    "packit/two-members.pit",
    "diskdoubler/ddb.dd",
    "fat/notes-12.img.gz",
    "mac-edit/classic.img.gz",
])
def test_edit_metadata_can_be_passed_back(fixture, simple_zip_bytes):
    if fixture == "zip":
        tx = unretro.Loader(data=simple_zip_bytes, name="a.zip").edit()
        tx.set_attributes("hello.txt", type_code="TEXT", creator_code=b"\0\1\2\3")
        data, name = tx.commit_bytes(), "a.zip"
    elif fixture == "tar":
        data, name = permissions_tar(), "a.tar"
    else:
        data, name = (UNRETRO_TESTDATA / fixture).read_bytes(), Path(fixture).name
        if name.endswith(".gz"):
            data, name = gzip.decompress(data), name[:-3]

    before = {
        path: attributes_of(metadata)
        for path, metadata in metadata_by_path(data, name).items()
        if metadata is not None and FORK not in path
    }
    assert before
    tx = unretro.Loader(data=data, name=name).edit()
    for path, attributes in before.items():
        tx.set_attributes(path, **attributes)
    edited = metadata_by_path(tx.commit_bytes(), name)
    assert {path: attributes_of(edited[path]) for path in before} == before


def test_pbzx_payload_is_read():
    path = UNRETRO_TESTDATA / "pbzx" / "payload.pbzx"
    assert unretro.detect_format(str(path)) == unretro.ContainerFormat.Pbzx
    assert not unretro.ContainerFormat.Pbzx.is_multi_file
    files = {e.path: e.read() for e in unretro.Loader(data=path.read_bytes(), name="Payload")}
    assert files["Payload/Payload/./App"] == b"app data\n"


def test_dms_archives_are_read():
    folder = UNRETRO_TESTDATA / "dms"
    dms = unretro.ContainerFormat.Dms
    assert dms.is_multi_file
    assert dms.name == "DMS Archive"
    for name in ("heavy2.dms", "files-203.fms"):
        assert unretro.detect_format(str(folder / name)) == dms

    data = (folder / "heavy2.dms").read_bytes()
    paths = [e.path for e in unretro.Loader(data=data, name="heavy2.dms")]
    assert paths
    assert all(path.startswith("heavy2.dms/heavy2.adf/") for path in paths)

    data = (folder / "files-203.fms").read_bytes()
    files = {e.path: e.size for e in unretro.Loader(data=data, name="files-203.fms")}
    assert files == {
        "files-203.fms/docs/long.txt": 25000,
        "files-203.fms/docs/short.txt": 2300,
        "files-203.fms/tools/simple": 3000,
    }

    data = (folder / "encrypted.dms").read_bytes()
    with pytest.warns(UserWarning, match="encrypted"):
        assert not list(unretro.Loader(data=data, name="encrypted.dms"))


def test_split_next_package_is_joined():
    path = UNRETRO_TESTDATA / "pkg" / "bundles.tar.gz"
    files = {e.path: e.read() for e in unretro.Loader(data=path.read_bytes(), name="b.tar.gz")}
    assert files["b.tar.gz/b.tar/Split.pkg/Split.tar.Z.1/Split.tar/./App"] == b"app data\n"


@pytest.mark.parametrize("fixture, expected", [
    ("cpio/newc.cpio", unretro.ContainerFormat.Cpio),
    ("xar/gzip.xar", unretro.ContainerFormat.Xar),
])
def test_cpio_and_xar_are_read_and_edited(fixture, expected):
    data = (UNRETRO_TESTDATA / fixture).read_bytes()
    assert unretro.detect_format(str(UNRETRO_TESTDATA / fixture)) == expected
    assert expected.is_multi_file

    tx = unretro.Loader(data=data, name="a.bin").edit()
    assert tx.read("docs/second") == b"linked data " * 20
    tx.replace("App", b"new")
    tx.add("docs/added", b"1", mode=0o600)
    tx.add_directory("new")
    tx.delete("hollow")
    data = tx.commit_bytes()
    assert unretro.Loader(data=data, name="a.bin").edit().read("App") == b"new"
    assert metadata_by_path(data, "a.bin")["docs/added"].mode == "-rw-------"


@pytest.mark.parametrize("ext, build", [("zip", _zip_tree), ("tar", _tar_tree)])
class TestEditFolders:
    """Empty folders in edit transactions."""

    MEMBERS = [("old/", b""), ("old/file", b"x"), ("implied/file", b"x")]

    @staticmethod
    def _tree(ext, data):
        """Names by whether they are a folder, read by the standard library."""
        if ext == "zip":
            with zipfile.ZipFile(io.BytesIO(data)) as zf:
                assert zf.testzip() is None
                return {i.filename.rstrip("/"): i.is_dir() for i in zf.infolist()}
        with tarfile.open(fileobj=io.BytesIO(data)) as tf:
            return {i.name: i.isdir() for i in tf.getmembers()}

    def test_add_and_delete(self, ext, build):
        tx = unretro.Loader(data=build(self.MEMBERS), name=f"a.{ext}").edit()
        assert tx.add_directory("new/deep") is None
        tx.add_directory("used")
        tx.add("used/file", b"data")
        with pytest.raises(unretro.EditError) as caught:
            tx.delete("old")
        assert (caught.value.kind, caught.value.path) == ("conflict", "old")
        tx.delete("old/file")
        tx.delete("old")
        data = tx.commit_bytes()
        assert self._tree(ext, data) == {
            "implied/file": False, "new/deep": True, "used": True, "used/file": False,
        }
        if ext == "zip":
            with zipfile.ZipFile(io.BytesIO(data)) as zf:
                info = zf.getinfo("new/deep/")
            assert info.external_attr == 0o40755 << 16 | 0x10
            assert (info.file_size, info.compress_type) == (0, zipfile.ZIP_STORED)
            assert info.date_time == (1980, 1, 1, 0, 0, 0)
        else:
            with tarfile.open(fileobj=io.BytesIO(data)) as tf:
                info = tf.getmember("new/deep")
            assert (info.mode, info.size, info.mtime) == (0o755, 0, 0)

    def test_errors_stage_nothing(self, ext, build):
        source = build(self.MEMBERS)
        tx = unretro.Loader(data=source, name=f"a.{ext}").edit()
        for path, kind in [
            ("old", "already_exists"),
            ("implied", "already_exists"),
            ("old/file", "already_exists"),
            ("old/file/below", "conflict"),
            ("new/", "invalid_path"),
            ("../new", "invalid_path"),
        ]:
            with pytest.raises(unretro.EditError) as caught:
                tx.add_directory(path)
            assert caught.value.kind == kind, path
        with pytest.raises(unretro.EditError) as caught:
            tx.delete("implied")
        assert caught.value.kind == "unsupported_member"
        assert tx.commit_bytes() == source

    def test_nested_view(self, ext, build):
        inner = build([("gone/", b"")])
        tx = unretro.Loader(data=gzip.compress(inner), name=f"a.{ext}.gz").edit()
        view = tx.container(f"a.{ext}")
        view.delete("gone")
        view.add_directory("new")
        with pytest.raises(unretro.EditError) as caught:
            view.add_directory("new")
        assert caught.value.containers == [f"a.{ext}.gz", f"a.{ext}"]
        with pytest.raises(unretro.EditError) as caught:
            tx.add_directory("new")
        assert caught.value.kind == "unsupported_member"
        assert self._tree(ext, gzip.decompress(tx.commit_bytes())) == {"new": True}

    def test_listed_after_reopening(self, tmp_path, ext, build):
        tx = unretro.Loader(data=build([("f", b"x")]), name=f"a.{ext}").edit()
        tx.add_directory("hollow")
        path = tmp_path / f"a.{ext}"
        path.write_bytes(tx.commit_bytes())
        assert sorted(unretro.listdir(str(path))) == ["f", "hollow"]
        assert unretro.listdir(f"{path}/hollow") == []


@pytest.mark.parametrize(
    "name, source",
    [
        ("a.lha", b"\0"),
        ("old.rar", b"RE~^\x07\0\0"),
        ("a.arj", UNRETRO_TESTDATA / "arj/m0.arj"),
        ("a.arc", UNRETRO_TESTDATA / "arc/small7.arc"),
        ("a.spk", UNRETRO_TESTDATA / "arc/small.spk"),
        ("a.sit", UNRETRO_TESTDATA / "stuffit/classic-m0-tree.sit"),
        ("five.sit", UNRETRO_TESTDATA / "stuffit/sit5-m0-tree.sit"),
        ("a.sitx", UNRETRO_TESTDATA / "stuffitx/solid.sitx"),
        ("a.cpt", UNRETRO_TESTDATA / "compactpro/test-image.cpt"),
        ("a.img", UNRETRO_TESTDATA / "fat/notes-16.img.gz"),
    ],
)
def test_empty_folders_in_other_formats(tmp_path, name, source):
    if not isinstance(source, bytes):
        source = source.read_bytes()
    if name == "a.img":
        source = gzip.decompress(source)
    tx = unretro.Loader(data=source, name=name).edit()
    tx.add_directory("hollow")
    tx.add("used/file", b"data")
    path = tmp_path / name
    path.write_bytes(tx.commit_bytes())
    assert {"hollow", "used"} <= set(unretro.listdir(str(path)))
    assert unretro.listdir(f"{path}/hollow") == []
    tx = unretro.Loader(path=str(path)).edit()
    with pytest.raises(unretro.EditError) as caught:
        tx.add_directory("hollow")
    assert caught.value.kind == "already_exists"
    tx.delete("hollow")
    path.write_bytes(tx.commit_bytes())
    assert "hollow" not in unretro.listdir(str(path))


@pytest.mark.parametrize("data, expected, number", [
    (b"WAD2" + struct.pack("<II", 1, 16) + b"data"
     + struct.pack("<III4x16s", 12, 4, 4, b"A"), unretro.ContainerFormat.Wad2, 52),
    (b"KenSilverman" + struct.pack("<I12sI", 1, b"A", 4) + b"data",
     unretro.ContainerFormat.Grp, 53),
    (b"DHF" + struct.pack("<13sI", b"A", 4) + b"data", unretro.ContainerFormat.Hog, 54),
    (b"HOG2" + struct.pack("<II56x36sIII", 1, 116, b"A", 0, 4, 86400) + b"data",
     unretro.ContainerFormat.Hog, 54),
], ids=["wad2", "grp", "dhf", "hog2"])
def test_game_archives_are_read_only(tmp_path, data, expected, number):
    path = tmp_path / "game"
    path.write_bytes(data)
    assert unretro.detect_format(str(path)) == expected == number
    assert expected.is_multi_file
    time = 86400 if data.startswith(b"HOG2") else None
    files = [(entry.name, entry.read(), entry.metadata and entry.metadata.modified)
             for entry in unretro.Loader(path=str(path))]
    assert files == [("A", b"data", time)]
    with pytest.raises(Exception, match="cannot edit archive"):
        unretro.Loader(path=str(path)).edit()


def test_amiga_hard_disk():
    path = str(UNRETRO_TESTDATA / "rdb" / "rdsk-block5.hdf.gz")
    assert unretro.ContainerFormat.Rdb == 57
    assert unretro.ContainerFormat.Rdb.is_multi_file
    entries = {entry.path[len(path):]: entry.read() for entry in unretro.Loader(path=path)}
    assert len(entries["/rdsk-block5.hdf/A/hello.txt"]) == 72
    assert unretro.listdir(path + "/rdsk-block5.hdf") == ["A", "B", "C"]
    with pytest.raises(Exception, match="cannot edit archive"):
        unretro.Loader(path=path).edit().container("rdsk-block5.hdf")


@pytest.mark.parametrize("expected, number, name", [
    (unretro.ContainerFormat.StuffItX, 59, "StuffIt X Archive"),
    (unretro.ContainerFormat.PackIt, 60, "PackIt Archive"),
    (unretro.ContainerFormat.DiskDoubler, 61, "DiskDoubler File"),
    (unretro.ContainerFormat.Arc, 62, "ARC Archive"),
    (unretro.ContainerFormat.Zoo, 63, "ZOO Archive"),
])
def test_older_archive_formats(expected, number, name):
    assert expected == number
    assert expected.name == name
    assert expected.is_multi_file


@pytest.mark.parametrize("name", ["solid.sitx", "sections.sitx", "program.exe"])
def test_stuffitx_archives_are_read(name):
    path = UNRETRO_TESTDATA / "stuffitx" / name
    assert unretro.detect_format(str(path)) == unretro.ContainerFormat.StuffItX
    rows = [line.split("\t") for line in
            (path.parent / "manifest.tsv").read_text(encoding="utf-8").splitlines()]
    expected = [int(size) for archive, member, size, _ in rows
                if archive == name and "..namedfork" not in member]
    entries = unretro.Loader(path=str(path)).with_max_depth(1)
    assert [len(entry.read()) for entry in entries] == expected


def test_stuffitx_archive_is_edited():
    def read(data):
        loader = unretro.Loader(data=data, name="a.sitx").with_max_depth(1)
        return {entry.relative_path: entry.read() for entry in loader}

    data = (UNRETRO_TESTDATA / "stuffitx/solid.sitx").read_bytes()
    expected = read(data)
    member = next(iter(expected))
    expected[member] = b"other content" * 1000
    tx = unretro.Loader(data=data, name="a.sitx").edit()
    tx.replace(member, expected[member])
    tx.set_attributes(member, modified=1_000_000_000, mode=0o640)
    edited = tx.commit_bytes()
    assert read(edited) == expected
    metadata = metadata_by_path(edited, "a.sitx")[member]
    assert (metadata.modified, metadata.mode) == (1_000_000_000, "-rw-r-----")


@pytest.mark.parametrize("fixture, expected", [
    ("mscompress", unretro.ContainerFormat.MsCompress),
    ("nsis", unretro.ContainerFormat.Nsis),
    ("inno", unretro.ContainerFormat.InnoSetup),
    ("wise", unretro.ContainerFormat.Wise),
    ("msi", unretro.ContainerFormat.Msi),
    ("vise", unretro.ContainerFormat.InstallerVise),
    ("tome", unretro.ContainerFormat.AppleTome),
    ("packit", unretro.ContainerFormat.PackIt),
    ("diskdoubler", unretro.ContainerFormat.DiskDoubler),
    ("arc", unretro.ContainerFormat.Arc),
    ("zoo", unretro.ContainerFormat.Zoo),
])
def test_fixtures_are_read(fixture, expected):
    assert expected.is_multi_file == (fixture != "mscompress")
    files = [p for p in sorted((UNRETRO_TESTDATA / fixture).rglob("*")) if p.is_file()]
    archives = [str(p) for p in files if unretro.detect_format(str(p)) == expected]
    assert archives
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        assert any(len(list(unretro.Loader(path=p))) > 0 for p in archives)
