"""Wraps a portable release ZIP (SSHTunnelManager.exe + THIRD-PARTY-NOTICES.txt) into an MSI.

usage: python scripts/package-msi.py <SSHTunnelManager-x.y.z-windows-x64.zip> <x.y.z>   (Windows, Python <= 3.12)
"""
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import NAMESPACE_URL, uuid5
from zipfile import ZipFile

import msilib
from msilib import schema, sequence


def identifier(name):
    return "{" + str(uuid5(NAMESPACE_URL, "urn:sshtunnelmanager:" + name)).upper() + "}"


def build(archive, version):
    output = archive.with_suffix(".msi")
    with TemporaryDirectory() as directory, ZipFile(archive) as package:
        staging = Path(directory)
        database = msilib.init_database(str(staging / output.name), schema, "SSH Tunnel Manager",
                                        identifier("product-x64-" + version), version, "SSH Tunnel Manager")
        def add(table, rows):
            msilib.add_data(database, table, rows)

        info = database.GetSummaryInformation(3)
        info.SetProperty(msilib.PID_TEMPLATE, "x64;1033")
        info.SetProperty(msilib.PID_WORDCOUNT, 10)
        info.Persist()
        del info
        add("Property", [("UpgradeCode", identifier("upgrade-x64")), ("INSTALLLEVEL", "1"),
                         ("SecureCustomProperties", "PREVIOUS;NEWER"), ("ARPNOMODIFY", "1")])
        add("Directory", [("TARGETDIR", None, "SourceDir"), ("LocalAppDataFolder", "TARGETDIR", "."),
                          ("Programs", "LocalAppDataFolder", "Programs"),
                          ("INSTALLDIR", "Programs", "SSHTUN~1|SSH Tunnel Manager"),
                          ("ProgramMenuFolder", "TARGETDIR", ".")])
        add("Feature", [("Main", None, "SSH Tunnel Manager", None, 0, 1, "INSTALLDIR", 0)])
        add("Component", [("Application", identifier("application-x64"), "INSTALLDIR", 256, None, "Executable"),
                          ("Menu", identifier("menu-x64"), "ProgramMenuFolder", 260, None, "MenuMarker")])
        add("FeatureComponents", [("Main", "Application"), ("Main", "Menu")])
        add("Registry", [("MenuMarker", 1, r"Software\SSHTunnelManager\Installer", "StartMenu", "1", "Menu")])
        add("Shortcut", [("StartMenu", "ProgramMenuFolder", "SSHTUN~1|SSH Tunnel Manager", "Menu", "[#Executable]",
                         None, "SSH Tunnel Manager", None, None, None, 1, "INSTALLDIR")])
        add("Upgrade", [(identifier("upgrade-x64"), None, version, None, 0, None, "PREVIOUS"),
                        (identifier("upgrade-x64"), version, None, None, 2, None, "NEWER")])
        add("LaunchCondition", [("NOT NEWER", "A newer version is already installed.")])
        add("InstallExecuteSequence", sequence.InstallExecuteSequence)
        add("InstallUISequence", [row for row in sequence.InstallUISequence if row[2] > 0])
        cabinet = msilib.CAB("payload.cab")
        for key, name, short in [("Executable", "SSHTunnelManager.exe", "SSHTUN~1.EXE"),
                                 ("Notices", "THIRD-PARTY-NOTICES.txt", "NOTICE~1.TXT")]:
            payload = staging / name
            payload.write_bytes(package.read(name))
            index, _ = cabinet.append(str(payload), name, key)
            add("File", [(key, "Application", short + "|" + name, payload.stat().st_size,
                          version if key == "Executable" else None, None, 512, index)])
        cabinet.commit(database)
        database.Commit()
        del database
        output.write_bytes((staging / output.name).read_bytes())
    return output


if __name__ == "__main__":
    print(build(Path(sys.argv[1]), sys.argv[2]))
