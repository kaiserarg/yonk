Chart.prototype.destroy = function(easingDecimal) {
  this.clear();
  Chart.pluginService.notifyPlugins('destory', [this, easingDecimal]);
  delete Chart.instances[this.id];
};
