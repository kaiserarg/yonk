import argparse


def parser():
    p = argparse.ArgumentParser()
    p.add_argument("--format", help="Output format: csv, html, json, text, toml, yaml")
    return p
