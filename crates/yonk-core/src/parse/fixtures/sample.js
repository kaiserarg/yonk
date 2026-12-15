'use strict';

const fs = require('fs');
import path from 'path';
import { readFile } from 'fs/promises';

// Reads the config.
async function loadConfig(file) {
  return JSON.parse(await readFile(file, 'utf8'));
}

function* ids() {
  yield 1;
}

let counter = 0, other = 1;

class Store extends Base {
  #items = [];

  add(item) {
    this.#items.push(item);
  }

  // Number of items.
  get size() {
    return this.#items.length;
  }
}

const render = () => <div className="x">{counter}</div>;

module.exports = { loadConfig };
